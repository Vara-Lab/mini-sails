use mini_sails::*;

// Test 3: Contract with helpers
#[sails_contract]
mod TestHelpers {
    use sails_rs::prelude::*;

    #[sails_state]
    pub struct State {
        pub count: u64,
    }

    impl State {
        #[sails_constructor]
        pub fn new() -> Self {
            State { count: 0 }
        }

        // Helper function - should be preserved
        fn internal_add(&mut self, amount: u64) {
            self.count += amount;
        }

        fn validate(&self, amount: u64) -> bool {
            amount > 0 && amount < 100
        }

        #[sails_command]
        pub fn add(&mut self, amount: u64) -> Result<u64, String> {
            if !self.validate(amount) {
                return Err("Invalid amount".to_string());
            }
            self.internal_add(amount);
            Ok(self.count)
        }

        #[sails_query]
        pub fn get(&self) -> u64 {
            self.count
        }
    }
}

#[test]
fn test_helpers_preserved() {
    let program = TestHelpers::new();
    
    // Helpers should be accessible on the State type
    // (This is more of a compilation test)
    drop(program);
}