//! Which navigations an artifact web view may make: the host it was given,
//! once per load, and frames that start empty. Nothing with an address.

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Allow,
    Refuse,
}

#[derive(Default, Debug)]
pub(crate) struct Gate {
    host: bool,
}

impl Gate {
    /// Call before each load of a host document.
    pub(crate) fn arm(&mut self) {
        self.host = true;
    }

    /// The page's frame and any frame it makes are `about:` documents, which
    /// inherit its sandbox and policy and load nothing. A page that reloads
    /// itself is stopped, so one doing it forever does not spin.
    pub(crate) fn decide(
        &mut self,
        main_frame: bool,
        url: &str,
        download: bool,
        reload: bool,
    ) -> Verdict {
        let empty =
            url == "about:blank" || url == "about:srcdoc" || url.starts_with("about:srcdoc#");
        if download || reload {
            Verdict::Refuse
        } else if main_frame {
            if url == "about:blank" && std::mem::take(&mut self.host) {
                Verdict::Allow
            } else {
                Verdict::Refuse
            }
        } else if empty {
            Verdict::Allow
        } else {
            Verdict::Refuse
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_loads_once_and_nothing_with_an_address_loads() {
        let mut gate = Gate::default();
        assert_eq!(
            gate.decide(true, "about:blank", false, false),
            Verdict::Refuse
        );
        gate.arm();
        assert_eq!(
            gate.decide(true, "about:blank", false, false),
            Verdict::Allow
        );
        for url in ["about:srcdoc", "about:blank", "about:srcdoc#top"] {
            assert_eq!(
                gate.decide(false, url, false, false),
                Verdict::Allow,
                "{url}"
            );
            assert_eq!(
                gate.decide(false, url, true, false),
                Verdict::Refuse,
                "{url}"
            );
        }
        let reload = gate.decide(false, "about:srcdoc", false, true);
        assert_eq!(reload, Verdict::Refuse);
        for (main, url) in [
            (true, "about:blank"),
            (true, "about:srcdoc"),
            (true, "http://127.0.0.1:1/"),
            (false, "http://127.0.0.1:1/"),
            (false, "file:///etc/hosts"),
            (false, "data:text/html,x"),
            (false, "blob:null/x"),
            (false, "custom-scheme://x"),
        ] {
            assert_eq!(
                gate.decide(main, url, false, false),
                Verdict::Refuse,
                "{url}"
            );
        }
    }
}
