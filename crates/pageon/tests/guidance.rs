//! Check caller vocabulary independently of the transport that selected it.
use pageon::{ActionError, LoadError, Surface};

fn blocked(url: &str, reason: &str) -> LoadError {
    LoadError::Blocked {
        url: url.into(),
        reason: reason.into(),
    }
}

#[test]
fn permission_hints_use_the_callers_vocabulary() {
    for (error, flag, python, rust) in [
        (
            LoadError::LocalFilesOff("x".into()),
            "--allow-files",
            "allow_files=True",
            "LoadOptions::allow_files",
        ),
        (
            blocked("http://[::1]:8000", "private network address"),
            "--private-network loopback",
            "private_network=\"loopback\"",
            "LoadOptions::loopback",
        ),
        (
            blocked("http://10.1.1.1", "private network address"),
            "--private-network allow",
            "private_network=True",
            "LoadOptions::allow_private_network",
        ),
        (
            blocked("https://x.test", "robots.txt disallows"),
            "--robots ignore",
            "robots=\"respect\"",
            "LoadOptions::robots",
        ),
        (
            blocked("https://x.test", "policy: outside"),
            "--read-origin",
            "read_origins",
            "Config::read_origin",
        ),
        (
            LoadError::TooLarge(1),
            "--max-bytes",
            "max_bytes=N",
            "Config::max_bytes",
        ),
        (
            LoadError::Timeout(1),
            "--timeout",
            "timeout_s=60",
            "Config::timeout",
        ),
        (
            LoadError::ReplayMiss("hidden".into()),
            "--record",
            "Browser(record=path)",
            "Config::record",
        ),
    ] {
        let action = ActionError::Navigation(error.clone());
        let ts = error.guidance_for(Surface::TypeScript);
        assert!(
            ts.contains("new Browser({ ") || ts.contains("robots: \"respect\""),
            "{ts}"
        );
        assert!(
            !ts.contains("--") && !ts.contains("::") && !ts.contains("=True"),
            "{ts}"
        );
        for (surface, expected) in [
            (Surface::Cli, flag),
            (Surface::Mcp, flag),
            (Surface::Python, python),
            (Surface::Rust, rust),
        ] {
            let g = error.guidance_for(surface);
            assert!(g.contains(expected), "{surface:?}: {g}");
            assert_eq!(action.guidance_for(surface), g);
            if surface == Surface::Mcp {
                assert!(g.starts_with("ask the user to start the server with "));
            }
            if surface == Surface::Python || surface == Surface::Rust {
                assert!(!g.contains("--"));
            }
            if surface != Surface::Rust {
                assert!(!g.contains("::"));
            }
            assert!(!g.contains("hidden"));
        }
    }
}

#[test]
fn action_hints_do_not_mix_interfaces() {
    for (error, expected) in [
        (
            ActionError::PasswordRequiresSecret,
            ["pageon type", "browser_type", "tab.type", "Action::Type"],
        ),
        (
            ActionError::Secret("hidden".into()),
            ["--secret", "--secret", "secrets=", "Config::secret"],
        ),
        (
            ActionError::File("hidden".into()),
            ["--file", "--file", "files=", "Config::file"],
        ),
        (
            ActionError::StaleRef("e1".into()),
            [
                "pageon observe",
                "browser_observe",
                "tab.observe",
                "Tab::observe_full",
            ],
        ),
    ] {
        for (surface, word) in [Surface::Cli, Surface::Mcp, Surface::Python, Surface::Rust]
            .into_iter()
            .zip(expected)
        {
            let g = error.guidance_for(surface);
            assert!(g.contains(word) && !g.contains("hidden"), "{g}");
            if surface != Surface::Mcp {
                assert!(!g.contains("browser_"), "{g}");
            }
            if surface == Surface::Mcp && g.contains("--") {
                assert!(g.starts_with("ask the user"), "{g}");
            }
        }
    }
}
