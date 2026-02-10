use mini_sails::*;


// Test 6: Empty state contract
#[sails_contract]
mod TestEmptyState {
    use sails_rs::prelude::*;

    #[sails_state]
    pub struct State;

    impl State {
        #[sails_constructor]
        pub fn new() -> Self {
            State
        }

        #[sails_command]
        pub fn ping(&mut self) -> String {
            "pong".to_string()
        }

        #[sails_query]
        pub fn info(&self) -> String {
            "Empty state contract".to_string()
        }
    }
}

#[test]
fn test_empty_state_works() {
    let program = TestEmptyState::new();
    let _service = program.test_empty_state_svc();
}