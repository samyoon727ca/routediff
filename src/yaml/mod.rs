//! Foundational YAML 1.2 span indexing, block-scalar refinement, and Core Schema scalar helpers.

pub mod scalar;
pub mod span;

pub use scalar::{
    canonical_tag_name, is_yaml_null, parse_yaml_bool, parse_yaml_float, parse_yaml_int,
    resolve_plain_scalar, resolve_scalar, CANONICAL_NAN_BITS,
};
pub use span::{refine_block_scalar_span, LineIndex};

#[cfg(test)]
mod tests;
