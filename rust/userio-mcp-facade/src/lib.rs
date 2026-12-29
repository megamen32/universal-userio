//! One reusable MCP facade over the UserIO connector contract v1.
//! Pure core: `config`, `routing`, `catalog`, `outcome`. I/O: `http`, `facade`, `mcp`.

pub mod catalog;
pub mod config;
pub mod facade;
pub mod http;
pub mod mcp;
pub mod outcome;
pub mod routing;
