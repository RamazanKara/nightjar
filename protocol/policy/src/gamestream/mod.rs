//! Moonlight's wire format for what the rest of this crate decides with: its replies in, its
//! launch query out.

mod app_list;
mod launch_query;

pub use app_list::{LEGACY_ORDERING, parse_app_list, parse_app_list_with_uuid};
