//! Camada pura da GUI do Mustel, compartilhada entre os backends gráficos.
//!
//! Nenhum módulo aqui conhece biblioteca de renderização ou de janela.

pub mod about_docs;
pub mod ai_chat;
pub mod completion_core;
pub mod fonts_choice;
pub mod navigation;
pub mod picker_fs;
pub mod toast_state;

pub use crate::actions;
pub use crate::activity_log;
pub use crate::desktop;
pub use crate::events;
pub use crate::query;
pub use crate::reference;
pub use crate::request;
pub use crate::runtime;
pub use crate::schema_cache;
pub use crate::selection;
pub use crate::update;
