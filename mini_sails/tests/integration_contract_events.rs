use mini_sails::*;

// Test 2: Contract with events
#[sails_contract]
mod TestEvents {
    use sails_rs::prelude::*;

    #[sails_event]
    #[derive(Debug)]
    pub enum Event {
        Incremented(u64),
        Reset,
    }

    #[sails_state]
    #[derive(Default)]
    pub struct State {
        pub value: u64,
    }

    impl State {
        #[sails_constructor]
        pub fn new() -> Self {
            State::default()
        }

        #[sails_command]
        pub fn increment(&mut self) -> u64 {
            self.value += 1;
            self.emit_event(Event::Incremented(self.value)).unwrap();
            self.value
        }

        #[sails_command]
        pub fn reset(&mut self) {
            self.value = 0;
            self.emit_event(Event::Reset).unwrap();
        }

        #[sails_query]
        pub fn get(&self) -> u64 {
            self.value
        }
    }
}

#[test]
fn test_events_compile() {
    let program = TestEvents::new();
    
    // Event enum should be accessible
    let _event = Event::Reset;
}