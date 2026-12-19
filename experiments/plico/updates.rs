pub mod panel;
use panel::{Event, Panel};
use plico_tree::{RebuildHandle, prelude::*};
mod feed;
use feed::{Reply, Source};
use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Wake, Waker},
};
use tyle::{Host, Tyle};
type Error = Box<dyn std::error::Error>;
// Store the task in Plico's mounted state. The waker only schedules a frame,
// so the VM never crosses threads. Unmounting drops the in-flight request.
struct Notify(RebuildHandle);
impl Wake for Notify {
    fn wake(self: Arc<Self>) {
        self.0.request();
    }
}
type Job = Pin<Box<dyn Future<Output = Result<Reply, Error>>>>;
struct Request {
    waker: Waker,
    job: Option<Job>,
}
#[derive(Clone, PartialEq, Tyle)]
struct Feed {
    loading: bool,
    message: String,
}
struct Updates {
    panel: Panel<Feed>,
    source: Source,
}
impl Updates {
    fn new(url: &str) -> Result<Self, Error> {
        let source = Source::new(url)?;
        let panel = Panel::compile_with(
            include_str!("updates.tyl"),
            "updates",
            || Host::new().bind("appTitle", 1, || String::from("Editor updates")),
            |_| {
                Ok(Feed {
                    loading: true,
                    message: "Checking for updates...".into(),
                })
            },
        )?;
        Ok(Self { panel, source })
    }
}
impl TreeView for Updates {
    fn show(&mut self, ui: &mut Ui<'_>) {
        scroll().size_full().padding(24.).show(ui, |ui| {
            ui.local_async(
                |handle| Request {
                    waker: Arc::new(Notify(handle)).into(),
                    job: Some(Box::pin(self.source.clone().load())),
                },
                |request, ui| {
                    self.panel.show(ui, |event, _, next| {
                        if event == Event::Submit {
                            request.job = Some(Box::pin(self.source.clone().load()));
                        } else if !next.loading {
                            request.job = None;
                        }
                        Ok(())
                    });
                    let Some(job) = &mut request.job else { return };
                    let std::task::Poll::Ready(result) =
                        job.as_mut().poll(&mut Context::from_waker(&request.waker))
                    else {
                        return;
                    };
                    request.job = None;
                    let mut next = self.panel.state().clone();
                    next.loading = false;
                    next.message = match result {
                        Ok(Ok(message)) => message,
                        Ok(Err(error)) => format!("Failed: {error}"),
                        Err(error) => format!("VM error: {error}"),
                    };
                    if let Err(error) = self.panel.set_state(next) {
                        eprintln!("Update failed: {error}");
                    }
                    ui.request_rebuild();
                },
            );
        });
    }
}

fn main() -> Result<(), Error> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let _entered = rt.enter();
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "http://127.0.0.1:8765/latest.json".into());
    plico_desktop::run_tree(
        Updates::new(&url)?,
        plico_desktop::WindowOptions::new()
            .title("Editor updates")
            .initial_inner_size(680, 460),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use feed::LIMIT;
    use plico_renderer::FrameSource;
    use plico_tree::{Size, TreeTester};
    use std::time::Duration;
    use std::{
        io::{BufRead, BufReader, Write},
        net::{TcpListener, TcpStream},
        time::Instant,
    };

    // Hold the socket open until the test has exercised the UI. Only service
    // actual wake notifications, so a missing waker fails the test.
    fn until<T>(
        ui: &mut TreeTester<Updates>,
        mut check: impl FnMut(&mut TreeTester<Updates>) -> Option<T>,
    ) -> T {
        let start = Instant::now();
        loop {
            if ui.source.poll_async() {
                ui.frame();
                ui.frame();
            }
            if let Some(t) = check(ui) {
                return t;
            }
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "stalled: {}",
                ui.view().panel.state().message
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    fn request(ui: &mut TreeTester<Updates>, server: &TcpListener) -> TcpStream {
        if !ui.view().panel.state().loading {
            ui.click_button("Refresh");
        }
        ui.frame();
        assert!(ui.has_text("Checking for updates..."));
        let (tx, rx) = std::sync::mpsc::channel();
        let server = server.try_clone().unwrap();
        std::thread::spawn(move || {
            let (socket, _) = server.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut lines = BufReader::new(&socket).lines();
            assert_eq!(lines.next().unwrap().unwrap(), "GET /latest.json HTTP/1.1");
            while !lines.next().unwrap().unwrap().is_empty() {}
            tx.send(socket).unwrap();
        });
        until(ui, |_| rx.try_recv().ok())
    }
    fn respond(mut socket: TcpStream, status: &str, body: &str) -> std::io::Result<()> {
        write!(
            socket,
            "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }
    #[test]
    fn http_while_interacting_cancel_retry_and_recover() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let _entered = rt.enter();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let app = Updates::new(&format!(
            "http://{}/latest.json",
            server.local_addr().unwrap()
        ))
        .unwrap();
        let mut ui = TreeTester::with_viewport(app, Size::new(680., 460.));
        let old = request(&mut ui, &server);
        assert!(ui.has_text("Editor updates"));
        ui.click_button("Cancel");
        ui.frame();
        assert!(ui.has_text("Cancelled"));
        let second = request(&mut ui, &server);
        ui.click_button("Count");
        ui.frame();
        assert!(ui.has_text("Clicks: 1"));
        assert_eq!(ui.view().panel.last_updates(), 1);
        let _ = respond(old, "200 OK", "broken");
        respond(
            second,
            "200 OK",
            r#"{"version":"1.2","notes":"New themes"}"#,
        )
        .unwrap();
        until(&mut ui, |u| {
            u.has_text("Version 1.2 · New themes").then_some(())
        });
        assert!(ui.has_text("Clicks: 1"));
        assert_eq!(ui.view().panel.last_updates(), 2);
        for (status, body, expected) in [
            ("503 Busy", "", "Failed: HTTP 503"),
            ("200 OK", "broken", "Failed: Invalid release data"),
            ("200 OK", &"a".repeat(LIMIT + 1), "Failed: Feed too large"),
            (
                "200 OK",
                r#"{"version":"2","notes":"OK"}"#,
                "Version 2 · OK",
            ),
        ] {
            let socket = request(&mut ui, &server);
            respond(socket, status, body).unwrap();
            until(&mut ui, |u| u.has_text(expected).then_some(()));
        }
    }
}
