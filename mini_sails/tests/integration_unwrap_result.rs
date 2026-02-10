use mini_sails::*;

#[sails_contract]
mod TestUnwrapResult {
    use sails_rs::prelude::*;

    #[sails_state]
    #[derive(Default)]
    pub struct State {
        pub count: u64,
    }

    impl State {
        #[sails_constructor]
        pub fn new(initial: u64) -> Self {
            State { count: initial }
        }

        #[sails_command(unwrap_result)]
        pub fn decrement(&mut self) -> Result<u64, String> {
            self.count = self
                .count
                .checked_sub(1)
                .ok_or("Cannot be negative".to_string())?;
            Ok(self.count)
        }

        #[sails_query]
        pub fn get(&self) -> u64 {
            self.count
        }
    }
}

#[test]
fn test_unwrap_result_compiles() {
    let program = TestUnwrapResult::new(10);
    let _service = program.test_unwrap_result_svc();
}