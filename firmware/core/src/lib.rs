//! Hardware-independent logic of the QSFP Booster firmware, tested on the
//! host: module memory maps ([`module`]), the per-port state machine
//! ([`port`]), fan control ([`fan`]), web authentication ([`auth`]), the
//! console's command language ([`cmdline`]) and text reports ([`report`]).

pub mod auth;
pub mod cmdline;
pub mod fan;
pub mod module;
pub mod port;
pub mod report;
pub mod sff8024;
pub mod units;
