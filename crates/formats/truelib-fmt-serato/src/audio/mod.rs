//! Safe modification of audio files: payload hashing ([`payload`]), the guarded rewrite
//! protocol ([`guard`]) and the lofty-based tag writer ([`tagwrite`]).
//!
//! Nothing in this crate modifies an audio file except through [`guard::guarded_rewrite`].

pub mod guard;
pub mod payload;
pub mod tagwrite;
