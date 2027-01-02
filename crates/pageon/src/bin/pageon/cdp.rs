//! `pageon cdp`: a browser for Puppeteer, Playwright and BiDi clients.

use std::process::ExitCode;

use clap::Args;

use crate::options::{LocalAddress, SessionArgs};
use crate::output::Output;

/// Serve a sandboxed browser over the Chrome DevTools Protocol and WebDriver BiDi, for
/// Puppeteer, Playwright and BiDi clients. Tested with puppeteer-core 26.3.0 and playwright-core 1.66.1.
///
/// Connect with the ws:// URLs it prints (they hold a per-run secret):
///   puppeteer.connect({ browserWSEndpoint: 'ws://127.0.0.1:9222/devtools/browser/<secret>' })
///   chromium.connectOverCDP('ws://127.0.0.1:9222/devtools/browser/<secret>')
///   puppeteer.connect({ browserWSEndpoint: 'ws://127.0.0.1:9222/session/<secret>',
///                       protocol: 'webDriverBiDi' })
/// Clients that connect to http://127.0.0.1:9222 need --discovery.
///
/// pageon implements the CDP subset Puppeteer and Playwright use: pages, frames and
/// navigation, evaluate and handles, selectors, locators and waiting, clicks and typing,
/// cookies, events and screenshots. Methods it lacks fail at once with what to use
/// instead. The agent view is one call away:
/// `(await page.createCDPSession()).send('Pageon.observe')`, and set-of-marks another:
/// `send('Pageon.screenshot', {marks: true})`. Over BiDi: `pageon:observe` and `pageon:act`.
///
/// Listens on 127.0.0.1 only; serves one client and exits when it disconnects.
#[derive(Args)]
#[command(verbatim_doc_comment, visible_alias = "bidi")]
pub struct CdpArgs {
    #[command(flatten)]
    local: LocalAddress,
    /// Port on 127.0.0.1 (0: pick a free one).
    #[arg(long, default_value_t = 9222)]
    port: u16,
    /// Allow WebSocket connections from a web origin (repeatable; `*` for any). Browsers
    /// send an Origin, Node clients do not.
    #[arg(long, value_name = "ORIGIN")]
    allow_origin: Vec<String>,
    /// Serve `/json/version` and `/json/list` for clients that discover the WebSocket URL
    /// over HTTP (Playwright's `connectOverCDP('http://…')`). Any local process can then
    /// read the URL; prefer connecting to the printed `ws://` URL.
    #[arg(long)]
    discovery: bool,
    #[command(flatten)]
    session: SessionArgs,
}

/// Says what `--allow-origin '*'` opens.
pub fn warn_of_any_origin(allowed: &[String]) {
    if allowed.iter().any(|o| o == "*") {
        eprintln!(
            "warning: --allow-origin '*' lets any web page you open in a browser drive pageon"
        );
    }
}

impl CdpArgs {
    pub fn run(mut self, output: &mut Output) -> ExitCode {
        if let Err(code) = self.local.grant(&mut self.session.network, output) {
            return code;
        }
        warn_of_any_origin(&self.allow_origin);
        serve(self.port, self.allow_origin, self.discovery, &self.session)
    }
}

fn serve(port: u16, allow_origins: Vec<String>, discovery: bool, s: &SessionArgs) -> ExitCode {
    let prepared = match s.prepare(None) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let r = prepared.run(false, |env| {
        let server = pageon::cdp::server::Server::bind(pageon::cdp::server::ServerOptions {
            port,
            allow_origins,
            discovery,
        })
        .map_err(|e| {
            eprintln!(
                "error: cannot listen on 127.0.0.1:{port}: {e}\n  pick another --port, or --port 0 for a free one"
            );
            ExitCode::from(2)
        })?;
        let options = prepared.options.clone();
        let failed = |e: String| {
            eprintln!("error: {e}");
            ExitCode::from(3)
        };
        // Written when the client pauses, and at the end.
        let mut file = s.state_file();
        if s.network.no_sandbox {
            let session = prepared.session(env);
            use pageon::cdp::server::{Input, Proto};
            let mut cdp = Some(pageon::cdp::Session::new(&session, options.clone()));
            let mut bidi: Option<pageon::bidi::Session<'_, _>> = None;
            eprintln!("DevTools listening on {}", server.ws_url());
            eprintln!("WebDriver BiDi listening on {}", server.bidi_url());
            server
                .serve(&mut |proto, input| {
                    if proto == Proto::Bidi && bidi.is_none() {
                        let c = cdp.take().unwrap_or_else(|| {
                            pageon::cdp::Session::new(&session, options.clone())
                        });
                        bidi = Some(pageon::bidi::Session::over(c));
                    }
                    if let (Input::Idle(_), Some(file)) = (&input, &mut file) {
                        file.follow_or_warn(|seen| Ok(session.storage_state_since(seen)));
                    }
                    Ok(match (bidi.as_mut(), cdp.as_mut(), input) {
                        (Some(b), _, Input::Message(m)) => b.handle(m),
                        (Some(b), _, Input::Idle(ms)) => b.idle(ms),
                        (None, Some(c), Input::Message(m)) => c.handle(m),
                        (None, Some(c), Input::Idle(ms)) => c.idle(ms),
                        (None, None, _) => Vec::new(),
                    })
                })
                .map_err(failed)?;
            drop(bidi);
            drop(cdp);
            if let Some(file) = &mut file {
                file.follow_or_warn(|seen| Ok(session.storage_state_since(seen)));
            }
        } else {
            let mut sb = prepared.sandbox(env)?;
            if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
                eprintln!("{}", sb.receipt());
            }
            eprintln!("DevTools listening on {}", server.ws_url());
            eprintln!("WebDriver BiDi listening on {}", server.bidi_url());
            server
                .serve(&mut |proto, input| {
                    use pageon::cdp::server::{Input, Proto};
                    if let (Input::Idle(_), Some(file)) = (&input, &mut file) {
                        file.follow_or_warn(|seen| {
                            sb.storage_state_since(seen).map_err(|e| e.to_string())
                        });
                    }
                    match (proto, input) {
                        (Proto::Cdp, Input::Message(m)) => sb.cdp(m, options.clone()),
                        (Proto::Cdp, Input::Idle(ms)) => sb.cdp_idle(ms, options.clone()),
                        (Proto::Bidi, Input::Message(m)) => sb.bidi(m, options.clone()),
                        (Proto::Bidi, Input::Idle(ms)) => sb.bidi_idle(ms, options.clone()),
                    }
                    .map_err(|e| e.to_string())
                })
                .map_err(failed)?;
            if let Some(file) = &mut file {
                file.follow_or_warn(|seen| sb.storage_state_since(seen).map_err(|e| e.to_string()));
            }
        }
        Ok(())
    });
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => code,
    }
}
