pub use sails_rs_macros::{event, export, program, service};

pub mod cell {
    pub use core::cell::RefCell;
}

pub mod scale_codec {
    pub trait Encode {}
    impl<T> Encode for T {}
    
    pub trait Decode {}
    impl<T> Decode for T {}
}

pub mod scale_info {
    pub trait TypeInfo {}
    impl<T> TypeInfo for T {}
}

pub mod prelude {
    pub use crate::{event, export, program, service};
    pub use crate::cell::RefCell;
    pub use crate::scale_codec::{Encode, Decode};
    pub use crate::scale_info::TypeInfo;

    pub type ActorId = u64;

    #[derive(Clone, Debug)]
    pub struct Syscall;

    impl Syscall {
        pub fn message_source() -> ActorId {
            0
        }

        pub fn message_value() -> u128 {
            0
        }

        pub fn value_available() -> u128 {
            0
        }
    }

    #[derive(Clone, Debug)]
    pub struct CommandReply<T> {
        pub payload: T,
        pub value: Option<u128>,
    }

    impl<T> CommandReply<T> {
        pub fn new(payload: T) -> Self {
            Self {
                payload,
                value: None,
            }
        }

        pub fn with_value(mut self, value: u128) -> Self {
            self.value = Some(value);
            self
        }
    }

    pub trait EventEmitter {
        fn emit_event<E>(&mut self, _event: E) -> Result<(), ()> {
            Ok(())
        }
    }

    impl<T> EventEmitter for T {}

    #[derive(Clone, Debug)]
    pub struct ContractService;

    impl ContractService {
        pub fn new() -> Self {
            Self
        }
    }

    impl Default for ContractService {
        fn default() -> Self {
            Self::new()
        }
    }
}
