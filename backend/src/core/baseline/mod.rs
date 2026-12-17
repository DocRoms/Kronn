//! origin/main's redactors, joined to every surface; changed only to read a JSON name once for
//! all its values and cut leaf paths at 256 bytes (linear time), to read a Notify step's URL as
//! free text (the export's webhook URL rule masks one that can carry a credential), and comments
//! carry no tickets.
#![allow(dead_code, unused_imports)]

pub mod export_secrets;
pub mod redact;
