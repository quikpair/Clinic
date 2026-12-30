pub mod abdm;
pub mod account;
mod accounts;
pub mod activity;
pub mod assistants;
pub mod attendance;
pub mod attendance_settings;
pub mod billing;
pub mod bills;
pub mod booking_steps;
pub mod bookings;
pub mod central;
pub mod consult;
pub mod devices;
pub mod doctor_tools;
pub mod doctors;
pub mod drawer;
pub mod expenses;
pub mod imports;
pub mod lab;
pub mod leave;
mod letters;
pub(crate) mod lists;
pub mod login;
pub mod messages;
pub mod my_notifications;
pub mod orders;
pub mod packages;
pub mod patients;
pub mod pay_first;
pub mod pay_online;
pub mod payouts;
pub mod pharmacy;
pub mod plan;
pub mod prices;
mod prints;
pub mod queue;
pub mod reports;
pub mod salary;
pub mod sale_returns;
pub mod scans;
pub mod settings;
pub mod setup;
pub mod sharing;
pub mod staff;
pub mod stock;
pub mod sync;
pub mod tasks;
pub mod this_pc;
pub mod today;
pub mod transfers;
pub mod vitals;
pub mod whatsapp;

/// Payment method chips shared by the two counters.
pub fn methods() -> Vec<(String, String)> {
    [("cash", "Cash"), ("upi", "UPI"), ("card", "Card")].into_iter().map(|(a, b)| (a.to_owned(), b.to_owned())).collect()
}
