use mini_sails::*;
use sails_rs::prelude::*;

// Test 1: Basic counter contract
#[sails_contract]
mod TestCounter {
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

        #[sails_command]
        pub fn increment(&mut self) -> u64 {
            self.count += 1;
            self.count
        }

        #[sails_command]
        pub fn add(&mut self, amount: u64) -> u64 {
            self.count += amount;
            self.count
        }

        #[sails_query]
        pub fn get(&self) -> u64 {
            self.count
        }
    }
}

#[test]
fn test_counter_instantiation() {
    // Test that the generated program can be instantiated
    let program = TestCounter::new(10);
    
    // The program should have the state field wrapped in RefCell
    // This is more of a compilation test - if it compiles, the structure is correct
    drop(program);
}

#[test]
fn test_service_creation() {
    let program = TestCounter::new(0);
    let _service = program.test_counter_svc();
    
    // If this compiles, the service can be created correctly
}