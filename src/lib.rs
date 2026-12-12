//! Graft: a canonical program form for agents, with a thin view for people.
//!
//! The program is stored as typed units with stable ids. Text is a
//! rendering of it. See the README for the model.

pub mod check;
pub mod emit;
pub mod expr;
pub mod gen;
pub mod host;
pub mod merge;
pub mod model;
pub mod project;
pub mod run;
pub mod sandbox;
pub mod types;
pub mod verify;
pub mod view;
pub mod yaml;

pub use model::Unit;
