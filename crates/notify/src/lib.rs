//! WhatsApp for ClinicFlow (doc 16). Same behaviour as today's app: Embedded Signup (new number or coexistence
//! with the WhatsApp Business app), one webhook URL for every tenant, an inbox per tenant, and an outbox worker.

mod booking;
pub mod config;
pub mod flow_crypto;
pub mod graph;
pub mod pay;
pub mod push;
pub mod quikpair;
pub mod reach;
pub mod templates;
pub mod whatsapp;

pub use config::{Config, Driver};
pub use graph::{FakeGraph, Graph, GraphError, MetaGraph, NumberDetails};
