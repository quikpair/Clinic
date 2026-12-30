//! Repositories, one per module. Each write goes through a [`crate::Tx`] and the change log.

pub mod abdm;
pub mod accounts;
pub mod activity;
pub mod admin;
pub mod ai;
pub mod approvals;
pub mod attendance;
pub mod auth;
pub mod billing;
pub mod bills;
pub mod booking_steps;
pub mod bookings;
pub mod cash;
pub mod catalog;
pub mod central;
pub mod clinical;
pub mod closures;
pub mod demo;
pub mod doctor_tools;
pub mod doctors;
pub mod encounters;
pub mod expenses;
pub mod export;
pub mod feedback;
pub mod fhir;
pub mod imports;
pub mod lab;
pub mod leave;
pub mod letters;
pub mod notifications;
pub mod packages;
pub mod patient_care;
pub mod patient_messages;
pub mod patient_record;
pub mod patients;
pub mod pay_first;
pub mod pay_online;
pub mod payouts;
pub mod payroll;
pub mod pharmacy;
pub mod portal;
pub mod prescription;
pub mod price_list;
pub mod purchasing;
pub mod queue;
pub mod radiology;
pub mod reminders;
pub mod report_email;
pub mod report_links;
pub mod reports;
pub mod reservations;
pub mod sale_returns;
pub mod setup;
pub mod sign_in;
pub mod staff_push;
pub mod stock;
pub mod stock_alerts;
pub mod tasks;
pub mod transfers;
pub mod whatsapp;

/// Booleans are stored as 0/1 BIGINT so the same SQL runs everywhere.
pub fn flag(b: bool) -> i64 {
    b as i64
}
