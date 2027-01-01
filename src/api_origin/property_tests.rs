//! Properties of the trusted-origin policy over generated near misses.
//!
//! This origin decides where `vk reply` and `vk watch` send credentials, and a
//! table of examples cannot cover the spellings a URL parser accepts. Each
//! input is assembled from parts whose meaning is known here, so the expected
//! answer never comes from the code under test. The parent module
//! [`super`] holds the policy and its named examples.

use super::ApiOrigin;
use proptest::prelude::*;
use proptest::sample::select;
use proptest::test_runner::{Config, TestRunner};

/// Hosts that name a loopback address, with the spelling requests should use.
const LOOPBACK_HOSTS: &[(&str, &str)] = &[
    ("127.0.0.1", "127.0.0.1"),
    ("127.0.0.1.", "127.0.0.1"),
    ("127.1", "127.0.0.1"),
    ("127.8.9.10", "127.8.9.10"),
    ("127.255.255.254", "127.255.255.254"),
    ("[::1]", "[::1]"),
    ("[0:0:0:0:0:0:0:1]", "[::1]"),
];

/// Near misses: names that resemble loopback or GitHub, and other addresses.
const OTHER_HOSTS: &[&str] = &[
    "localhost",
    "LOCALHOST",
    "localhost.",
    "127.0.0.1.example.com",
    "127.0.0.1.nip.io",
    "example.com",
    "128.0.0.1",
    "0.0.0.0",
    "10.0.0.1",
    "[::]",
    "[::2]",
    "[::ffff:127.0.0.1]",
    "[::ffff:7f00:1]",
    "api.github.com",
    "API.GITHUB.COM",
    "api.github.com.example.com",
];

/// Port suffixes, with the suffix that survives normalization for plain HTTP.
const PORTS: &[(&str, &str)] = &[
    ("", ""),
    (":", ""),
    (":80", ""),
    (":080", ""),
    (":0", ":0"),
    (":1", ":1"),
    (":443", ":443"),
    (":8080", ":8080"),
    (":65535", ":65535"),
];

/// One input, split into the parts a caller could type.
#[derive(Debug, Clone)]
struct Parts {
    /// Scheme without its separator.
    scheme: &'static str,
    /// Empty, or credentials ending in `@`.
    userinfo: &'static str,
    /// Host as typed.
    host: &'static str,
    /// Empty, or a port with its colon.
    port: &'static str,
    /// Path, query and fragment as typed.
    tail: String,
}

impl Parts {
    fn text(&self) -> String {
        let Self {
            scheme,
            userinfo,
            host,
            port,
            tail,
        } = self;
        format!("{scheme}://{userinfo}{host}{port}{tail}")
    }

    /// The origin the policy should produce, decided from the parts alone.
    fn expected(&self) -> Option<String> {
        let is_plain = self.userinfo.is_empty() && self.tail.bytes().all(|byte| byte == b'/');
        if !is_plain {
            return None;
        }
        if (self.scheme, self.host, self.port) == ("https", "api.github.com", "") {
            return Some("https://api.github.com".to_owned());
        }
        if !self.scheme.eq_ignore_ascii_case("http") {
            return None;
        }
        let (_, host) = LOOPBACK_HOSTS
            .iter()
            .find(|(typed, _)| *typed == self.host)?;
        let (_, port) = PORTS.iter().find(|(typed, _)| *typed == self.port)?;
        Some(format!("http://{host}{port}"))
    }
}

/// Inputs the policy should accept.
fn acceptable() -> impl Strategy<Value = Parts> {
    let slashes = "/{0,3}";
    let loopback = (
        select(vec!["http", "HTTP", "Http"]),
        select(LOOPBACK_HOSTS),
        select(PORTS),
        slashes,
    )
        .prop_map(|(scheme, (host, _), (port, _), tail)| Parts {
            scheme,
            userinfo: "",
            host,
            port,
            tail,
        });
    let github = slashes.prop_map(|tail| Parts {
        scheme: "https",
        userinfo: "",
        host: "api.github.com",
        port: "",
        tail,
    });
    prop_oneof![4 => loopback, 1 => github]
}

/// An acceptable input with exactly one part made unacceptable, so that each
/// rule has to hold on its own.
fn one_defect() -> impl Strategy<Value = Parts> {
    let userinfo = select(vec!["user@", "user:secret@", ":secret@"]);
    let path = select(vec!["/x", "/graphql", "/a/b", "/%2F", "/x/"]);
    let query = select(vec!["?", "?a=1", "/?a=1"]);
    let fragment = select(vec!["#", "#x", "/#x"]);
    let host = select(OTHER_HOSTS);
    let scheme = select(vec!["https", "ftp", "ws"]);
    (
        acceptable(),
        0..6_u8,
        userinfo,
        path,
        query,
        fragment,
        host,
        scheme,
    )
        .prop_map(
            |(mut parts, defect, userinfo, path, query, fragment, host, scheme)| {
                match defect {
                    0 => parts.userinfo = userinfo,
                    1 => parts.tail = path.to_owned(),
                    2 => parts.tail = query.to_owned(),
                    3 => parts.tail = fragment.to_owned(),
                    4 => {
                        // Plain HTTP, so that only the host is at fault.
                        parts.scheme = "http";
                        parts.host = host;
                    }
                    _ => {
                        // A loopback host, so that only the scheme is at fault.
                        parts.scheme = scheme;
                        parts.host = "127.0.0.1";
                    }
                }
                parts
            },
        )
}

/// Acceptable inputs and near misses in the same sample.
fn any_input() -> impl Strategy<Value = Parts> {
    prop_oneof![acceptable(), one_defect()]
}

proptest! {
    #[test]
    fn accepted_origins_are_github_or_bare_http_loopback(parts in any_input()) {
        let accepted = ApiOrigin::parse(&parts.text()).ok().map(ApiOrigin::into_string);
        prop_assert_eq!(accepted, parts.expected(), "input {:?}", parts.text());
    }

    #[test]
    fn reparsing_an_accepted_origin_changes_nothing(parts in acceptable()) {
        let first = ApiOrigin::parse(&parts.text()).expect("acceptable input");
        let second = ApiOrigin::parse(&first.clone().into_string());
        prop_assert_eq!(second, Ok(first), "input {:?}", parts.text());
    }

    #[test]
    fn any_single_defect_is_refused(parts in one_defect()) {
        prop_assert_eq!(parts.expected(), None, "the generator must make a defect");
        prop_assert!(ApiOrigin::parse(&parts.text()).is_err(), "input {:?}", parts.text());
    }
}

/// Guards the first property against a sample made only of refusals.
#[test]
fn the_sample_holds_accepted_and_refused_inputs() {
    let mut runner = TestRunner::new(Config::with_cases(512));
    let accepted = std::cell::Cell::new(0_u32);
    runner
        .run(&any_input(), |parts| {
            if ApiOrigin::parse(&parts.text()).is_ok() {
                accepted.set(accepted.get() + 1);
            }
            Ok(())
        })
        .expect("sampling cannot fail");
    let accepted = accepted.get();
    assert!(
        (100..412).contains(&accepted),
        "expected a mixed sample, accepted {accepted} of 512"
    );
}
