use proc_macro::TokenStream;
use proc_macro_error2::{abort, proc_macro_error};
use quote::{format_ident, quote};
use syn::{
    parse::{Parse, ParseStream},
    parse_macro_input, parse_quote,
    punctuated::Punctuated,
    Attribute, Block, Expr, ExprCall, ExprMethodCall, FnArg, Ident, ImplItem, ImplItemFn, Item, 
    ItemEnum, ItemFn, ItemImpl, ItemMod, ItemStruct, ItemUse, Meta, Pat, PatIdent, ReturnType, 
    Signature, Stmt, Token, Type, TypePath,
};
use convert_case::{Case, Casing};
use std::collections::{HashMap, HashSet};

fn rewrite_self_in_constructor(block: &Block, state_ident: &Ident) -> Block {
    use syn::fold::Fold;
    
    struct SelfToStateRewriter {
        state_ident: Ident,
    }
    
    impl Fold for SelfToStateRewriter {
        fn fold_expr_struct(&mut self, mut node: syn::ExprStruct) -> syn::ExprStruct {
            if let syn::Path { segments, .. } = &node.path {
                if segments.len() == 1 && segments[0].ident == "Self" {
                    let state_ident = &self.state_ident;
                    node.path = parse_quote! { #state_ident };
                }
            }
            syn::fold::fold_expr_struct(self, node)
        }
        
        fn fold_expr_call(&mut self, mut node: syn::ExprCall) -> syn::ExprCall {
            if let Expr::Path(expr_path) = node.func.as_ref() {
                if let Some(first_segment) = expr_path.path.segments.first() {
                    if first_segment.ident == "Self" {
                        let state_ident = &self.state_ident;
                        let remaining: Vec<_> = expr_path.path.segments.iter().skip(1).collect();
                        
                        if remaining.is_empty() {
                            let new_path: syn::ExprPath = parse_quote! { #state_ident };
                            node.func = Box::new(Expr::Path(new_path));
                        } else {
                            let mut new_segments = Punctuated::new();
                            new_segments.push(parse_quote! { #state_ident });
                            for seg in remaining {
                                new_segments.push(seg.clone());
                            }
                            let new_path = syn::ExprPath {
                                attrs: expr_path.attrs.clone(),
                                qself: None,
                                path: syn::Path {
                                    leading_colon: None,
                                    segments: new_segments,
                                },
                            };
                            node.func = Box::new(Expr::Path(new_path));
                        }
                    }
                }
            }
            syn::fold::fold_expr_call(self, node)
        }
        
        fn fold_type(&mut self, node: Type) -> Type {
            match node {
                Type::Path(mut type_path) => {
                    if type_path.path.is_ident("Self") {
                        let state_ident = &self.state_ident;
                        type_path.path = parse_quote! { #state_ident };
                        Type::Path(type_path)
                    } else {
                        Type::Path(type_path)
                    }
                }
                _ => node,
            }
        }
    }
    
    let mut rewriter = SelfToStateRewriter {
        state_ident: state_ident.clone(),
    };
    
    rewriter.fold_block(block.clone())
}

#[derive(Debug, Clone)]
struct ExternalFnInfo {
    pub fn_name: String,
    pub state_type: String,
    pub params: Vec<(String, String)>,  // (name, ty;e)
    pub return_type: String,
    pub is_mut: bool,
}

inventory::collect!(ExternalFnInfo);

fn get_registered_external_functions() -> Vec<ExternalFnInfo> {
    inventory::iter::<ExternalFnInfo>()
        .cloned()
        .collect()
}

fn reconstruct_signature_from_info(info: &ExternalFnInfo) -> Signature {
    let fn_ident = format_ident!("{}", info.fn_name);
    let state_ident = format_ident!("{}", info.state_type);
    
    let first_param: FnArg = if info.is_mut {
        parse_quote! { state: &mut #state_ident }
    } else {
        parse_quote! { state: &#state_ident }
    };
    
    let other_params: Vec<FnArg> = info.params.iter()
        .map(|(name, ty_str)| {
            let param_ident = format_ident!("{}", name);
            let ty: Type = syn::parse_str(ty_str)
                .unwrap_or_else(|_| parse_quote! { () });
            parse_quote! { #param_ident: #ty }
        })
        .collect();
    
    let return_type: ReturnType = if info.return_type == "()" {
        ReturnType::Default
    } else {
        let ty: Type = syn::parse_str(&info.return_type)
            .unwrap_or_else(|_| parse_quote! { () });
        parse_quote! { -> #ty }
    };
    
    let mut inputs = Punctuated::new();
    inputs.push(first_param);
    for param in other_params {
        inputs.push(param);
    }
    
    Signature {
        constness: None,
        asyncness: None,
        unsafety: None,
        abi: None,
        fn_token: Default::default(),
        ident: fn_ident,
        generics: Default::default(),
        paren_token: Default::default(),
        inputs,
        variadic: None,
        output: return_type,
    }
}

fn convert_registered_to_external_function(info: &ExternalFnInfo) -> ExternalFunction {
    ExternalFunction {
        ident: format_ident!("{}", info.fn_name),
        signature: reconstruct_signature_from_info(info),
    }
}

#[proc_macro_attribute]
pub fn external_fn(_args: TokenStream, item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as ItemFn);
    
    let fn_name = input.sig.ident.to_string();
    let fn_ident = &input.sig.ident;
    
    let first_param = input.sig.inputs.first()
        .unwrap_or_else(|| {
            abort!(
                input.sig,
                "#[external_fn] requires at least one parameter (&mut State)"
            );
        });
    
    let (state_type, is_mut) = match first_param {
        FnArg::Typed(pat_type) => {
            if let Type::Reference(type_ref) = pat_type.ty.as_ref() {
                let is_mut = type_ref.mutability.is_some();
                
                if let Type::Path(type_path) = type_ref.elem.as_ref() {
                    let state_type = type_path.path.segments.last()
                        .map(|seg| seg.ident.to_string())
                        .unwrap_or_else(|| {
                            abort!(pat_type.ty, "The type of state could not be determined");
                        });
                    (state_type, is_mut)
                } else {
                    abort!(pat_type.ty, "The first parameter must be set &mut State");
                }
            } else {
                abort!(pat_type.ty, "The first parameter must be a reference");
            }
        }
        _ => abort!(first_param, "The first parameter must be &mut State"),
    };
    
    let params: Vec<(String, String)> = input.sig.inputs.iter()
        .skip(1)
        .filter_map(|arg| {
            if let FnArg::Typed(pat_type) = arg {
                let name = if let Pat::Ident(pat_ident) = pat_type.pat.as_ref() {
                    pat_ident.ident.to_string()
                } else {
                    String::from("_")
                };
                let ty_str = quote!(#pat_type.ty).to_string();
                Some((name, ty_str))
            } else {
                None
            }
        })
        .collect();
    
    let return_type = match &input.sig.output {
        ReturnType::Default => String::from("()"),
        ReturnType::Type(_, ty) => quote!(#ty).to_string(),
    };
    
    let param_pairs = params.iter().map(|(name, ty)| {
        quote! { (#name.to_string(), #ty.to_string()) }
    });
    
    let module_name = format_ident!("__sails_external_{}", fn_ident);
    
    let param_literals = params.iter().map(|(name, ty)| {
        let name_str = name.as_str();
        let ty_str = ty.as_str();
        quote! { (#name_str, #ty_str) }
    });
    
    let registration = quote! {
        #[allow(non_snake_case)]
        mod #module_name {
            use ::inventory;
            
            #[derive(Debug, Clone)]
            struct ExternalFnInfo {
                fn_name: &'static str,
                state_type: &'static str,
                params: &'static [(&'static str, &'static str)],
                return_type: &'static str,
                is_mut: bool,
            }
            
            ::inventory::collect!(ExternalFnInfo);
            
            const PARAMS: &[(&str, &str)] = &[#(#param_literals),*];
            
            ::inventory::submit! {
                ExternalFnInfo {
                    fn_name: #fn_name,
                    state_type: #state_type,
                    params: PARAMS,
                    return_type: #return_type,
                    is_mut: #is_mut,
                }
            }
        }
    };
    
    let expanded = quote! {
        #input
        #registration
    };
    
    TokenStream::from(expanded)
}

#[proc_macro_attribute]
pub fn sails_state(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

#[proc_macro_attribute]
pub fn service_name(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

#[proc_macro_attribute]
pub fn sails_constructor(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

#[proc_macro_attribute]
pub fn sails_command(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

#[proc_macro_attribute]
pub fn sails_query(_args: TokenStream, item: TokenStream) -> TokenStream {
    item
}

#[proc_macro_attribute]
pub fn sails_io(_args: TokenStream, item: TokenStream) -> TokenStream {
    use syn::Item;
    
    let input: Item = parse_macro_input!(item);
    
    let expanded = match input {
        Item::Enum(mut enum_item) => {
            let derives: Attribute = parse_quote! {
                #[derive(Encode, Decode, TypeInfo, Debug, Clone)]
            };
            let codec_attr: Attribute = parse_quote! {
                #[codec(crate = sails_rs::scale_codec)]
            };
            let scale_info_attr: Attribute = parse_quote! {
                #[scale_info(crate = sails_rs::scale_info)]
            };
            
            enum_item.attrs.insert(0, scale_info_attr);
            enum_item.attrs.insert(0, codec_attr);
            enum_item.attrs.insert(0, derives);
            
            quote! { #enum_item }
        }
        Item::Struct(mut struct_item) => {
            let derives: Attribute = parse_quote! {
                #[derive(Encode, Decode, TypeInfo, Debug, Clone)]
            };
            let codec_attr: Attribute = parse_quote! {
                #[codec(crate = sails_rs::scale_codec)]
            };
            let scale_info_attr: Attribute = parse_quote! {
                #[scale_info(crate = sails_rs::scale_info)]
            };
            
            struct_item.attrs.insert(0, scale_info_attr);
            struct_item.attrs.insert(0, codec_attr);
            struct_item.attrs.insert(0, derives);
            
            quote! { #struct_item }
        }
        _ => {
            abort!(
                proc_macro2::Span::call_site(),
                "#[sails_io] only can be applied to structs or enums"
            );
        }
    };
    
    TokenStream::from(expanded)
}

/// Macro para eventos
#[proc_macro_attribute]
pub fn sails_event(_args: TokenStream, item: TokenStream) -> TokenStream {
    let mut input = parse_macro_input!(item as ItemEnum);
    
    let event_attr: Attribute = parse_quote! { #[event] };
    let derives: Attribute = parse_quote! {
        #[derive(Decode, Encode, TypeInfo, Debug)]
    };
    let codec_attr: Attribute = parse_quote! {
        #[codec(crate = sails_rs::scale_codec)]
    };
    let scale_info_attr: Attribute = parse_quote! {
        #[scale_info(crate = sails_rs::scale_info)]
    };
    
    input.attrs.insert(0, scale_info_attr);
    input.attrs.insert(0, codec_attr);
    input.attrs.insert(0, derives);
    input.attrs.insert(0, event_attr);
    
    TokenStream::from(quote! { #input })
}

struct ContractArgs {
    payable: bool,
}

impl Parse for ContractArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut payable = false;

        if input.is_empty() {
            return Ok(Self { payable });
        }

        let args: Punctuated<Ident, Token![,]> = input.parse_terminated(Ident::parse, Token![,])?;
        for ident in args {
            if ident == "payable" {
                payable = true;
            } else {
                return Err(syn::Error::new_spanned(
                    ident,
                    "Invalid argument. Use only #[sails_contract] or #[sails_contract(payable)].",
                ));
            }
        }

        Ok(Self { payable })
    }
}

#[derive(Clone)]
struct ServiceInfo {
    state_struct: ItemStruct,
    state_ident: Ident,
    service_name: Option<String>,
    event_enum: Option<Ident>,
    constructor: Option<ImplItemFn>,
    commands: Vec<MarkedCommand>,
    queries: Vec<ImplItemFn>,
    state_helpers: Vec<ImplItemFn>,
    service_helpers: Vec<ImplItemFn>,
}

#[derive(Clone)]
struct MarkedCommand {
    function: ImplItemFn,
    unwrap_result: bool,
}

#[derive(Clone)]
struct ExternalFunction {
    ident: Ident,
    signature: Signature,
}

#[proc_macro_attribute]
#[proc_macro_error]
pub fn sails_contract(args: TokenStream, item: TokenStream) -> TokenStream {
    let contract_args = parse_macro_input!(args as ContractArgs);
    let input_mod = parse_macro_input!(item as ItemMod);
    
    let mod_ident = input_mod.ident.clone();
    
    let items = match input_mod.content {
        Some((_brace, items)) => items,
        None => abort!(mod_ident, "Modulo must be inline witb content"),
    };
    
    let mut services: HashMap<String, ServiceInfo> = HashMap::new();
    let mut impl_blocks: Vec<ItemImpl> = vec![];
    let mut external_functions: Vec<ExternalFunction> = vec![];
    let mut user_imports: Vec<ItemUse> = vec![];
    let mut event_enums: Vec<ItemEnum> = vec![];
    let mut passthrough_items: Vec<Item> = vec![];
    
    for item in items {
        match item {
            Item::Use(u) => user_imports.push(u),
            
            Item::Struct(s) if has_attr(&s.attrs, "sails_state") => {
                let state_ident = s.ident.clone();
                let service_name = extract_service_name(&s.attrs);
                let event_enum = extract_event_from_state_attr(&s.attrs);
                
                let clean_struct = strip_attrs_from_struct(s, &["sails_state", "service_name"]);
                
                services.insert(
                    state_ident.to_string(),
                    ServiceInfo {
                        state_struct: clean_struct.clone(),
                        state_ident: clean_struct.ident.clone(),
                        service_name,
                        event_enum,
                        constructor: None,
                        commands: vec![],
                        queries: vec![],
                        state_helpers: vec![],
                        service_helpers: vec![],
                    }
                );
            }
            
            Item::Enum(e) if has_attr(&e.attrs, "sails_event") => {
                let mut enum_item = strip_attr_from_enum(e, "sails_event");
                // Agregar #[event] como hace la macro sails_event
                let event_attr: Attribute = parse_quote! { #[event] };
                enum_item.attrs.insert(0, event_attr);
                event_enums.push(enum_item);
            }
            
            Item::Fn(f) => {
                external_functions.push(ExternalFunction {
                    ident: f.sig.ident.clone(),
                    signature: f.sig.clone(),
                });
                passthrough_items.push(Item::Fn(f));
            }
            
            Item::Impl(imp) => impl_blocks.push(imp),
            
            other => passthrough_items.push(other),
        }
    }
    
    if services.is_empty() {
        abort!(mod_ident, "Needs at least one #[sails_state]");
    }
    
    let registered_external_fns = get_registered_external_functions();
    
    for registered in &registered_external_fns {
        let ext_fn = convert_registered_to_external_function(registered);
        external_functions.push(ext_fn);
    }
    
    // Optional
    if std::env::var("SAILS_DEBUG").is_ok() {
        eprintln!("=== External functions ===");
        eprintln!("Total: {}", external_functions.len());
        eprintln!("Registered: {}", registered_external_fns.len());
        for f in &registered_external_fns {
            eprintln!("  - {} (state: {})", f.fn_name, f.state_type);
        }
        eprintln!("=========================");
    }
    
    for impl_block in impl_blocks {
        let impl_type_name = extract_impl_type_name(&impl_block);
        
        if let Some(type_name) = impl_type_name {
            if let Some(service) = services.get_mut(&type_name) {
                for item in impl_block.items {
                    if let ImplItem::Fn(function) = item {
                        classify_function(function, service);
                    }
                }
            }
        }
    }
    
    let cross_service_deps = analyze_cross_service_dependencies(&services);

    let external_fn_usage = analyze_external_function_usage(&services, &external_functions);
    
    let program_attr = if contract_args.payable {
        quote! { #[program(payable)] }
    } else {
        quote! { #[program] }
    };
    
    let mut state_impls = vec![];
    let mut service_structs = vec![];
    let mut service_impls = vec![];
    let mut program_field_declarations = vec![]; 
    let mut program_field_names = vec![];        
    let mut program_field_initializers = vec![]; 
    let mut program_service_methods = vec![];
    let mut constructor_blocks = vec![];
    let mut all_constructor_params = vec![];
    
    let mut state_struct_defs: Vec<ItemStruct> = vec![];
    
    let mut sorted_services: Vec<_> = services.iter().collect();
    sorted_services.sort_by_key(|(name, _)| name.as_str());
    
    for (state_name, service_info) in sorted_services {
        let state_ident = &service_info.state_ident;
        let service_ident = format_ident!("{}Service", state_ident);
        
        state_struct_defs.push(service_info.state_struct.clone());
        
        let state_field = if state_name.to_lowercase().ends_with("state") {
            format_ident!("{}", state_name.to_case(Case::Snake))
        } else {
            format_ident!("{}_state", state_name.to_case(Case::Snake))
        };
        
        let has_helpers = !service_info.state_helpers.is_empty();
        let has_external_wrappers = external_fn_usage.get(state_name)
            .map(|v| !v.is_empty())
            .unwrap_or(false);
        
        if has_helpers || has_external_wrappers {
            let helpers = &service_info.state_helpers;
            let external_wrappers = generate_external_wrappers(
                state_ident,
                &external_fn_usage,
                &external_functions
            );
            
            state_impls.push(quote! {
                impl #state_ident {
                    #(#helpers)*
                    #(#external_wrappers)*
                }
            });
        }
        
        let service_fields = generate_service_fields(
            state_ident,
            &state_field,
            &cross_service_deps.get(state_name).cloned().unwrap_or_default(),
            &services
        );
        
        service_structs.push(quote! {
            pub struct #service_ident<'a> {
                #(#service_fields),*
            }
        });
        
        let service_impl = generate_service_impl(
            &service_ident,
            state_ident,
            &state_field,
            service_info,
            &cross_service_deps.get(state_name).cloned().unwrap_or_default(),
            &services,
            &external_fn_usage
        );
        
        service_impls.push(service_impl);
        
        let service_external_wrappers = generate_service_external_wrappers(
            state_ident,
            &state_field,
            &external_fn_usage,
            &external_functions
        );
        
        if !service_external_wrappers.is_empty() {
            service_impls.push(quote! {
                impl<'a> #service_ident<'a> {
                    #(#service_external_wrappers)*
                }
            });
        }
        
        program_field_declarations.push(quote! {
            #state_field: RefCell<#state_ident>
        });
        program_field_names.push(state_field.clone());
        program_field_initializers.push(state_field.clone());
        
        if let Some(constructor) = &service_info.constructor {
            for input in &constructor.sig.inputs {
                if let FnArg::Typed(pat_type) = input {
                    all_constructor_params.push(pat_type.clone());
                }
            }
            
            let param_names: Vec<_> = constructor.sig.inputs.iter()
                .filter_map(|arg| {
                    if let FnArg::Typed(pat_type) = arg {
                        if let Pat::Ident(pat_ident) = pat_type.pat.as_ref() {
                            Some(&pat_ident.ident)
                        } else { None }
                    } else { None }
                })
                .collect();
            
            let rewritten_body = rewrite_self_in_constructor(&constructor.block, state_ident);
            
            constructor_blocks.push(quote! {
                let #state_field = #rewritten_body;
            });
        } else {
            constructor_blocks.push(quote! {
                let #state_field = Default::default();
            });
        }
        
        let module_service_method = format_ident!("{}_svc", mod_ident.to_string().to_case(Case::Snake));
        let route_name = service_info.service_name.as_ref()
            .map(|n| syn::LitStr::new(n, service_ident.span()))
            .unwrap_or_else(|| syn::LitStr::new(&service_ident.to_string(), service_ident.span()));
        
        let service_new_args = generate_service_new_args(
            &state_field,
            &cross_service_deps.get(state_name).cloned().unwrap_or_default()
        );
        
        program_service_methods.push(quote! {
            #[export(route = #route_name)]
            pub fn #module_service_method(&self) -> #service_ident<'_> {
                #service_ident::new(#(#service_new_args),*)
            }
        });
    }
    
    let program_constructor = if all_constructor_params.is_empty() {
        quote! {
            pub fn new() -> Self {
                #(#constructor_blocks)*
                Self {
                    #(#program_field_names: RefCell::new(#program_field_initializers)),*
                }
            }
        }
    } else {
        quote! {
            pub fn new(#(#all_constructor_params),*) -> Self {
                #(#constructor_blocks)*
                Self {
                    #(#program_field_names: RefCell::new(#program_field_initializers)),*
                }
            }
        }
    };
    
    let mut external_fn_imports: Vec<proc_macro2::TokenStream> = vec![];
    for ext_fn in &external_functions {
        let fn_name = &ext_fn.ident;
        // Importar la función desde el scope externo (crate root)
        external_fn_imports.push(quote! {
            use crate::#fn_name;
        });
    }
    
    let expanded = quote! {
        use sails_rs::cell::RefCell;
        
        #(#user_imports)*
        #(#passthrough_items)*
        #(#external_fn_imports)*
        
        #(#event_enums)*
        
        #(#state_struct_defs)*
        
        #(#state_impls)*
        #(#service_structs)*
        #(#service_impls)*
        
        pub struct #mod_ident {
            #(#program_field_declarations),*
        }
        
        #program_attr
        impl #mod_ident {
            #program_constructor
            #(#program_service_methods)*
        }
    };
    
    TokenStream::from(expanded)
}

fn has_attr(attrs: &[Attribute], name: &str) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident(name))
}

fn strip_attrs_from_struct(mut s: ItemStruct, attr_names: &[&str]) -> ItemStruct {
    s.attrs.retain(|attr| {
        !attr_names.iter().any(|name| attr.path().is_ident(name))
    });
    s
}

fn strip_attr_from_enum(mut e: ItemEnum, attr_name: &str) -> ItemEnum {
    e.attrs.retain(|attr| !attr.path().is_ident(attr_name));
    e
}

fn strip_attrs_from_fn(mut function: ImplItemFn, attr_names: &[&str]) -> ImplItemFn {
    function.attrs.retain(|attr| {
        !attr_names.iter().any(|name| attr.path().is_ident(name))
    });
    function
}

fn extract_service_name(attrs: &[Attribute]) -> Option<String> {
    for attr in attrs {
        if attr.path().is_ident("service_name") {
            if let Meta::List(meta_list) = attr.meta.clone() {
                let tokens = meta_list.tokens.to_string();
                let cleaned = tokens
                    .trim()
                    .trim_matches('"')
                    .trim_matches('(')
                    .trim_matches(')')
                    .trim()
                    .trim_matches('"')
                    .to_string();
                return Some(cleaned);
            }
        }
    }
    None
}

fn extract_event_from_state_attr(attrs: &[Attribute]) -> Option<Ident> {
    for attr in attrs {
        if attr.path().is_ident("sails_state") {
            if let Meta::List(meta_list) = attr.meta.clone() {
                let tokens_str = meta_list.tokens.to_string();
                
                if let Some(event_part) = tokens_str.split("event").nth(1) {
                    let event_name = event_part
                        .trim()
                        .trim_start_matches('=')
                        .trim()
                        .split(&[',', ')'][..])
                        .next()
                        .unwrap_or("")
                        .trim();
                    
                    if !event_name.is_empty() {
                        return Some(format_ident!("{}", event_name));
                    }
                }
            }
        }
    }
    None
}

fn extract_impl_type_name(impl_block: &ItemImpl) -> Option<String> {
    if let Type::Path(TypePath { path, .. }) = impl_block.self_ty.as_ref() {
        path.segments.last().map(|seg| seg.ident.to_string())
    } else {
        None
    }
}

fn has_unwrap_result_attr(attrs: &[Attribute]) -> bool {
    for attr in attrs {
        if attr.path().is_ident("sails_command") || attr.path().is_ident("sails_query") {
            if let Meta::List(list) = attr.meta.clone() {
                if list.tokens.to_string().contains("unwrap_result") {
                    return true;
                }
            }
        }
    }
    false
}

fn has_self_receiver(function: &ImplItemFn) -> bool {
    function.sig.inputs.iter().any(|arg| matches!(arg, FnArg::Receiver(_)))
}

fn classify_function(function: ImplItemFn, service: &mut ServiceInfo) {
    if has_attr(&function.attrs, "sails_constructor") {
        let clean_fn = strip_attrs_from_fn(function, &["sails_constructor"]);
        
        // Validar que retorne Self o el tipo del estado
        if !returns_self_or_state(&clean_fn.sig, &service.state_ident) {
            abort!(
                clean_fn.sig.ident,
                "El constructor debe retornar Self o {}",
                service.state_ident
            );
        }
        
        service.constructor = Some(clean_fn);
    } else if has_attr(&function.attrs, "sails_command") {
        let unwrap_result = has_unwrap_result_attr(&function.attrs);
        let clean_fn = strip_attrs_from_fn(function, &["sails_command"]);

        let has_mut_self = clean_fn.sig.inputs.iter().any(|arg| {
            if let FnArg::Receiver(receiver) = arg {
                receiver.mutability.is_some()
            } else {
                false
            }
        });
        
        if !has_mut_self {
            abort!(
                clean_fn.sig.ident,
                "#[sails_command] requiere receiver &mut self"
            );
        }
        
        service.commands.push(MarkedCommand {
            function: clean_fn,
            unwrap_result,
        });
    } else if has_attr(&function.attrs, "sails_query") {
        let clean_fn = strip_attrs_from_fn(function, &["sails_query"]);
        
        let has_ref_self = clean_fn.sig.inputs.iter().any(|arg| {
            if let FnArg::Receiver(receiver) = arg {
                receiver.mutability.is_none()
            } else {
                false
            }
        });
        
        if !has_ref_self {
            abort!(
                clean_fn.sig.ident,
                "#[sails_query] requiere receiver &self (sin mut)"
            );
        }
        
        service.queries.push(clean_fn);
    } else {
        if has_self_receiver(&function) {
            service.state_helpers.push(function);
        } else {
            service.service_helpers.push(function);
        }
    }
}

fn returns_self_or_state(sig: &Signature, state_ident: &Ident) -> bool {
    match &sig.output {
        ReturnType::Type(_, ty) => match ty.as_ref() {
            Type::Path(type_path) => {
                let path = &type_path.path;
                path.is_ident("Self") || path.is_ident(state_ident)
            }
            _ => false,
        },
        _ => false,
    }
}

fn analyze_cross_service_dependencies(services: &HashMap<String, ServiceInfo>) -> HashMap<String, Vec<String>> {
    let mut dependencies: HashMap<String, Vec<String>> = HashMap::new();
    
    for (state_name, service_info) in services {
        let mut deps = HashSet::new();
        
        for command in &service_info.commands {
            extract_cross_service_deps_from_fn(&command.function, services, &mut deps);
        }
        
        for query in &service_info.queries {
            extract_cross_service_deps_from_fn(query, services, &mut deps);
        }
        
        deps.remove(state_name);
        
        dependencies.insert(state_name.clone(), deps.into_iter().collect());
    }
    
    dependencies
}

fn extract_cross_service_deps_from_fn(
    function: &ImplItemFn,
    services: &HashMap<String, ServiceInfo>,
    deps: &mut HashSet<String>
) {
    for input in &function.sig.inputs {
        if let FnArg::Typed(pat_type) = input {
            if let Type::Reference(type_ref) = pat_type.ty.as_ref() {
                if let Type::Path(TypePath { path, .. }) = type_ref.elem.as_ref() {
                    if let Some(segment) = path.segments.last() {
                        let type_name = segment.ident.to_string();
                        if services.contains_key(&type_name) {
                            deps.insert(type_name);
                        }
                    }
                }
            }
        }
    }
}

fn analyze_external_function_usage(
    services: &HashMap<String, ServiceInfo>,
    external_fns: &[ExternalFunction]
) -> HashMap<String, Vec<String>> {
    let mut usage: HashMap<String, Vec<String>> = HashMap::new();
    
    for (state_name, service_info) in services {
        let mut used_fns = HashSet::new();
        
        for command in &service_info.commands {
            find_external_fn_calls(&command.function.block, external_fns, &mut used_fns);
        }
        
        for query in &service_info.queries {
            find_external_fn_calls(&query.block, external_fns, &mut used_fns);
        }
        
        usage.insert(state_name.clone(), used_fns.into_iter().collect());
    }
    
    usage
}

fn find_external_fn_calls(
    block: &Block,
    external_fns: &[ExternalFunction],
    found: &mut HashSet<String>
) {
    use syn::visit::Visit;
    
    struct FnCallVisitor<'a> {
        external_fns: &'a [ExternalFunction],
        found: &'a mut HashSet<String>,
    }
    
    impl<'ast> Visit<'ast> for FnCallVisitor<'_> {
        fn visit_expr_call(&mut self, node: &'ast ExprCall) {
            if let Expr::Path(expr_path) = node.func.as_ref() {
                if let Some(segment) = expr_path.path.segments.last() {
                    let fn_name = segment.ident.to_string();
                    if self.external_fns.iter().any(|ef| ef.ident == fn_name) {
                        self.found.insert(fn_name);
                    }
                }
            }
            syn::visit::visit_expr_call(self, node);
        }
    }
    
    let mut visitor = FnCallVisitor { external_fns, found };
    visitor.visit_block(block);
}

fn generate_service_external_wrappers(
    state_ident: &Ident,
    state_field: &Ident,
    usage: &HashMap<String, Vec<String>>,
    external_fns: &[ExternalFunction]
) -> Vec<proc_macro2::TokenStream> {
    let state_name = state_ident.to_string();
    let used_fns = usage.get(&state_name).cloned().unwrap_or_default();
    
    let mut wrappers = vec![];
    
    for fn_name in used_fns {
        if let Some(ext_fn) = external_fns.iter().find(|ef| ef.ident == fn_name) {
            let wrapper_name = format_ident!("{}_wrapper", fn_name);
            let original_fn = &ext_fn.ident;
            
            // Verificar que el primer parámetro sea compatible con este estado
            let first_param_matches = ext_fn.signature.inputs.first()
                .and_then(|arg| {
                    if let FnArg::Typed(pat_type) = arg {
                        if let Type::Reference(type_ref) = pat_type.ty.as_ref() {
                            if let Type::Path(TypePath { path, .. }) = type_ref.elem.as_ref() {
                                if let Some(segment) = path.segments.last() {
                                    return Some(segment.ident == *state_ident);
                                }
                            }
                        }
                    }
                    None
                })
                .unwrap_or(false);
            
            if !first_param_matches {
                continue;
            }
            
            let params: Vec<_> = ext_fn.signature.inputs.iter()
                .skip(1)
                .collect();
            
            let param_names: Vec<_> = params.iter()
                .filter_map(|arg| {
                    if let FnArg::Typed(pat_type) = arg {
                        if let Pat::Ident(pat_ident) = pat_type.pat.as_ref() {
                            Some(&pat_ident.ident)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                })
                .collect();
            
            let return_type = &ext_fn.signature.output;
            
            wrappers.push(quote! {
                pub fn #wrapper_name(&mut self, #(#params),*) #return_type {
                    let mut state_ref = self.#state_field.borrow_mut();
                    #original_fn(&mut *state_ref, #(#param_names),*)
                }
            });
        }
    }
    
    wrappers
}

fn generate_external_wrappers(
    state_ident: &Ident,
    usage: &HashMap<String, Vec<String>>,
    external_fns: &[ExternalFunction]
) -> Vec<proc_macro2::TokenStream> {
    let state_name = state_ident.to_string();
    let used_fns = usage.get(&state_name).cloned().unwrap_or_default();
    
    let mut wrappers = vec![];
    
    for fn_name in used_fns {
        if let Some(ext_fn) = external_fns.iter().find(|ef| ef.ident == fn_name) {
            let wrapper_name = format_ident!("{}_wrapper", fn_name);
            let original_fn = &ext_fn.ident;
            
            let first_param_matches = ext_fn.signature.inputs.first()
                .and_then(|arg| {
                    if let FnArg::Typed(pat_type) = arg {
                        if let Type::Reference(type_ref) = pat_type.ty.as_ref() {
                            if let Type::Path(TypePath { path, .. }) = type_ref.elem.as_ref() {
                                if let Some(segment) = path.segments.last() {
                                    return Some(segment.ident == *state_ident);
                                }
                            }
                        }
                    }
                    None
                })
                .unwrap_or(false);
            
            if !first_param_matches {
                continue; 
            }
            
            let params: Vec<_> = ext_fn.signature.inputs.iter()
                .skip(1)
                .collect();
            
            let param_names: Vec<_> = params.iter()
                .filter_map(|arg| {
                    if let FnArg::Typed(pat_type) = arg {
                        if let Pat::Ident(pat_ident) = pat_type.pat.as_ref() {
                            Some(&pat_ident.ident)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                })
                .collect();
            
            let return_type = &ext_fn.signature.output;
            
            wrappers.push(quote! {
                pub fn #wrapper_name(&mut self, #(#params),*) #return_type {
                    #original_fn(self, #(#param_names),*)
                }
            });
        }
    }
    
    wrappers
}

fn generate_service_fields(
    state_ident: &Ident,
    state_field: &Ident,
    cross_deps: &[String],
    all_services: &HashMap<String, ServiceInfo>
) -> Vec<proc_macro2::TokenStream> {
    let mut fields = vec![quote! {
        #state_field: &'a RefCell<#state_ident>
    }];
    
    for dep in cross_deps {
        if let Some(dep_service) = all_services.get(dep) {
            let dep_ident = &dep_service.state_ident;
            let dep_field = format_ident!("{}_state", dep.to_case(Case::Snake));
            fields.push(quote! {
                #dep_field: &'a RefCell<#dep_ident>
            });
        }
    }
    
    fields
}

fn generate_service_new_args(
    state_field: &Ident,
    cross_deps: &[String]
) -> Vec<proc_macro2::TokenStream> {
    let mut args = vec![quote! { &self.#state_field }];
    
    for dep in cross_deps {
        let dep_field = format_ident!("{}_state", dep.to_case(Case::Snake));
        args.push(quote! { &self.#dep_field });
    }
    
    args
}

fn generate_service_impl(
    service_ident: &Ident,
    state_ident: &Ident,
    state_field: &Ident,
    service_info: &ServiceInfo,
    cross_deps: &[String],
    all_services: &HashMap<String, ServiceInfo>,
    external_usage: &HashMap<String, Vec<String>>
) -> proc_macro2::TokenStream {
    
    let new_params = generate_service_new_params(
        state_ident,
        state_field,
        cross_deps,
        all_services
    );
    
    let new_fields = generate_service_new_fields(state_field, cross_deps);
    
    let constructor = quote! {
        impl<'a> #service_ident<'a> {
            pub fn new(#(#new_params),*) -> Self {
                Self {
                    #(#new_fields),*
                }
            }
        }
    };
    
    let service_attr = if let Some(event_ident) = &service_info.event_enum {
        quote! { #[service(events = #event_ident)] }
    } else {
        quote! { #[service] }
    };
    
    let commands = service_info.commands.iter().map(|cmd| {
        generate_service_method(
            state_field,
            &cmd.function,
            true,
            cmd.unwrap_result,
            cross_deps,
            external_usage,
            state_ident
        )
    });
    
    let queries = service_info.queries.iter().map(|query| {
        generate_service_method(
            state_field,
            query,
            false,
            false,
            cross_deps,
            external_usage,
            state_ident
        )
    });
    
    let service_helpers = &service_info.service_helpers;
    
    quote! {
        #constructor
        
        #service_attr
        impl #service_ident<'_> {
            #(#service_helpers)*
            #(#commands)*
            #(#queries)*
        }
    }
}

fn generate_service_new_params(
    state_ident: &Ident,
    state_field: &Ident,
    cross_deps: &[String],
    all_services: &HashMap<String, ServiceInfo>
) -> Vec<proc_macro2::TokenStream> {
    let mut params = vec![quote! {
        #state_field: &'a RefCell<#state_ident>
    }];
    
    for dep in cross_deps {
        if let Some(dep_service) = all_services.get(dep) {
            let dep_ident = &dep_service.state_ident;
            let dep_field = format_ident!("{}_state", dep.to_case(Case::Snake));
            params.push(quote! {
                #dep_field: &'a RefCell<#dep_ident>
            });
        }
    }
    
    params
}

fn generate_service_new_fields(
    state_field: &Ident,
    cross_deps: &[String]
) -> Vec<proc_macro2::TokenStream> {
    let mut fields = vec![quote! { #state_field }];
    
    for dep in cross_deps {
        let dep_field = format_ident!("{}_state", dep.to_case(Case::Snake));
        fields.push(quote! { #dep_field });
    }
    
    fields
}

fn generate_service_method(
    state_field: &Ident,
    function: &ImplItemFn,
    is_command: bool,
    unwrap_result: bool,
    cross_deps: &[String],
    external_usage: &HashMap<String, Vec<String>>,
    state_ident: &Ident
) -> proc_macro2::TokenStream {
    let export_attr = if unwrap_result {
        quote! { #[export(unwrap_result)] }
    } else {
        quote! { #[export] }
    };
    
    let mut new_function = function.clone();
    
    new_function.sig.inputs = function.sig.inputs.iter()
        .filter(|arg| !is_cross_service_param(arg, cross_deps))
        .cloned()
        .collect();
    
    let mut block = new_function.block.clone();
    
    let needs_wrapper = body_accesses_self_fields(&block) || 
                        body_calls_self_methods(&block) ||
                        has_cross_service_params(function, cross_deps);
    
    if needs_wrapper {
        let cross_service_borrows = generate_cross_service_borrows(function, cross_deps);
        
        block = rewrite_self_to_self_underscore(block);
        
        block = rewrite_external_function_calls(block, external_usage, state_ident, cross_deps);
        
        let wrapper_stmt: Stmt = if is_command {
            parse_quote! { let mut _self = self.#state_field.borrow_mut(); }
        } else {
            parse_quote! { let _self = self.#state_field.borrow(); }
        };
        
        let mut new_stmts = Vec::with_capacity(
            block.stmts.len() + cross_service_borrows.len() + 1
        );
        
        new_stmts.extend(cross_service_borrows);
        
        new_stmts.push(wrapper_stmt);
        
        new_stmts.extend(block.stmts);
        
        block.stmts = new_stmts;
    }
    
    new_function.block = block;
    
    quote! {
        #export_attr
        #new_function
    }
}

fn has_cross_service_params(function: &ImplItemFn, cross_deps: &[String]) -> bool {
    function.sig.inputs.iter().any(|arg| is_cross_service_param(arg, cross_deps))
}

fn is_cross_service_param(arg: &FnArg, cross_deps: &[String]) -> bool {
    if let FnArg::Typed(pat_type) = arg {
        if let Type::Reference(type_ref) = pat_type.ty.as_ref() {
            if let Type::Path(TypePath { path, .. }) = type_ref.elem.as_ref() {
                if let Some(segment) = path.segments.last() {
                    let type_name = segment.ident.to_string();
                    return cross_deps.contains(&type_name);
                }
            }
        }
    }
    false
}

fn generate_cross_service_borrows(
    function: &ImplItemFn,
    cross_deps: &[String]
) -> Vec<Stmt> {
    let mut borrows = vec![];
    
    for input in &function.sig.inputs {
        if let FnArg::Typed(pat_type) = input {
            if let Pat::Ident(pat_ident) = pat_type.pat.as_ref() {
                if let Type::Reference(type_ref) = pat_type.ty.as_ref() {
                    if let Type::Path(TypePath { path, .. }) = type_ref.elem.as_ref() {
                        if let Some(segment) = path.segments.last() {
                            let type_name = segment.ident.to_string();
                            if cross_deps.contains(&type_name) {
                                let var_name = &pat_ident.ident;
                                let field_name = format_ident!("{}_state", type_name.to_case(Case::Snake));
                                
                                let borrow_stmt: Stmt = if type_ref.mutability.is_some() {
                                    parse_quote! {
                                        let mut #var_name = self.#field_name.borrow_mut();
                                    }
                                } else {
                                    parse_quote! {
                                        let #var_name = self.#field_name.borrow();
                                    }
                                };
                                
                                borrows.push(borrow_stmt);
                            }
                        }
                    }
                }
            }
        }
    }
    
    borrows
}

fn body_accesses_self_fields(block: &Block) -> bool {
    use syn::visit::Visit;

    struct FieldAccessVisitor {
        found: bool,
    }

    impl<'ast> Visit<'ast> for FieldAccessVisitor {
        fn visit_expr_field(&mut self, node: &'ast syn::ExprField) {
            if let Expr::Path(path) = node.base.as_ref() {
                if path.path.is_ident("self") || path.path.is_ident("_self") {
                    self.found = true;
                }
            }
            syn::visit::visit_expr_field(self, node);
        }
    }

    let mut visitor = FieldAccessVisitor { found: false };
    visitor.visit_block(block);
    visitor.found
}

fn body_calls_self_methods(block: &Block) -> bool {
    use syn::visit::Visit;

    struct MethodCallVisitor {
        found: bool,
    }

    impl<'ast> Visit<'ast> for MethodCallVisitor {
        fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
            if let Expr::Path(path) = node.receiver.as_ref() {
                if path.path.is_ident("self") {
                    self.found = true;
                }
            }
            syn::visit::visit_expr_method_call(self, node);
        }
    }

    let mut visitor = MethodCallVisitor { found: false };
    visitor.visit_block(block);
    visitor.found
}

fn rewrite_self_to_self_underscore(block: Block) -> Block {
    use syn::fold::Fold;

    struct SelfRewriter;

    impl Fold for SelfRewriter {
        fn fold_expr_field(&mut self, mut node: syn::ExprField) -> syn::ExprField {
            if let Expr::Path(path) = node.base.as_ref() {
                if path.path.is_ident("self") {
                    node.base = Box::new(parse_quote!(_self));
                }
            }
            syn::fold::fold_expr_field(self, node)
        }
        
        fn fold_expr_method_call(&mut self, mut node: ExprMethodCall) -> ExprMethodCall {
            if let Expr::Path(path) = node.receiver.as_ref() {
                if path.path.is_ident("self") {
                    let method_name = node.method.to_string();
                    
                    if method_name != "emit_event" {
                        node.receiver = Box::new(parse_quote!(_self));
                    }
                }
            }
            syn::fold::fold_expr_method_call(self, node)
        }
    }

    let mut rewriter = SelfRewriter;
    rewriter.fold_block(block)
}

fn rewrite_external_function_calls(
    block: Block,
    external_usage: &HashMap<String, Vec<String>>,
    state_ident: &Ident,
    cross_deps: &[String]
) -> Block {
    use syn::fold::Fold;
    
    let state_name = state_ident.to_string();
    let used_fns = external_usage.get(&state_name).cloned().unwrap_or_default();
    
    struct ExternalFnRewriter {
        used_fns: Vec<String>,
        cross_deps: Vec<String>,
    }
    
    impl Fold for ExternalFnRewriter {
        fn fold_expr_call(&mut self, node: ExprCall) -> ExprCall {
            if let Expr::Path(expr_path) = node.func.as_ref() {
                if let Some(segment) = expr_path.path.segments.last() {
                    let fn_name = segment.ident.to_string();
                    
                    if self.used_fns.contains(&fn_name) {
                        let wrapper_method = format_ident!("{}_wrapper", fn_name);
                        
                        let mut args = node.args.clone();
                        
                        if !args.is_empty() {
                            let receiver = self.determine_receiver(&args[0]);
                            
                            let remaining_args: Punctuated<Expr, Token![,]> = 
                                args.iter().skip(1).cloned().collect();
                            
                            let new_call: ExprCall = parse_quote! {
                                #receiver.#wrapper_method(#remaining_args)
                            };
                            
                            return new_call;
                        }
                    }
                }
            }
            
            syn::fold::fold_expr_call(self, node)
        }
    }
    
    impl ExternalFnRewriter {
        fn determine_receiver(&self, first_arg: &Expr) -> proc_macro2::TokenStream {
            let arg_str = quote!(#first_arg).to_string();
            
            if arg_str.trim() == "self" {
                quote! { _self }
            }

            else if arg_str.trim() == "_self" {
                quote! { _self }
            }
            else {
                quote! { #first_arg }
            }
        }
    }
    
    let mut rewriter = ExternalFnRewriter {
        used_fns,
        cross_deps: cross_deps.to_vec(),
    };
    
    rewriter.fold_block(block)
}


fn validate_no_self_underscore(block: &Block) {
    use syn::visit::Visit;

    struct SelfUnderscoreVisitor {
        found: bool,
    }

    impl<'ast> Visit<'ast> for SelfUnderscoreVisitor {
        fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
            if node.path.is_ident("self_") {
                self.found = true;
            }
            syn::visit::visit_expr_path(self, node);
        }
    }

    let mut visitor = SelfUnderscoreVisitor { found: false };
    visitor.visit_block(block);

    if visitor.found {
        abort!(
            block.brace_token.span.join(),
            "Don't use `self_` in the code. Use `self` directly.\n
            `self_` is reserved for intern use."
        );
    }
}
