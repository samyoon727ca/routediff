//! [Council] RouteDiff — replay-verified request diffs for ingress-nginx → Gateway API migrations

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_version() {
        assert_eq!(version(), "0.1.0");
    }
}
