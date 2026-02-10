use mini_sails::*;
use sails_rs::prelude::*;

#[sails_contract(payable)]
mod TestPayable {

    #[sails_state]
    pub struct State {
        pub balance: u128,
    }

    impl State {
        #[sails_constructor]
        pub fn new() -> Self {
            State { balance: 0 }
        }

        #[sails_command]
        pub fn deposit(&mut self) -> u128 {
            let value = Syscall::message_value();
            self.balance += value;
            self.balance
        }

        #[sails_command]
        pub fn withdraw(&mut self, amount: u128) -> CommandReply<u128> {
            if self.balance >= amount {
                self.balance -= amount;
                CommandReply::new(self.balance).with_value(amount)
            } else {
                panic!("Insufficient balance")
            }
        }

        #[sails_query]
        pub fn get_balance(&self) -> u128 {
            self.balance
        }
    }
}

#[test]
fn test_payable_instantiation() {
    let program = TestPayable::new();
    let _service = program.test_payable_svc();
}