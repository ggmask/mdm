use std::sync::OnceLock;

use mdm_models::AppEvent;

use crate::events::EventBus;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Dispatches both an in-app notification banner and (when enabled) a native Windows toast
/// via a dedicated serialized OS worker thread so burst completions never spawn concurrent
/// shells and the worker stays alive across Tokio runtime restarts in tests.
pub fn send_notification(
    events: &EventBus,
    enabled: bool,
    title: impl Into<String>,
    body: impl Into<String>,
    is_error: bool,
) {
    let title = title.into();
    let body = body.into();

    events.publish(AppEvent::Notification {
        title: title.clone(),
        body: body.clone(),
        is_error,
    });

    if !enabled {
        return;
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        static TOAST_TX: OnceLock<std::sync::mpsc::Sender<(String, String)>> = OnceLock::new();
        let tx = TOAST_TX.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<(String, String)>();
            let _ = std::thread::Builder::new()
                .name("mdm-toast".to_string())
                .spawn(move || {
                    while let Ok((mut t, mut b)) = rx.recv() {
                        // Coalesce burst backlog so only the latest toast fires.
                        let mut skipped = 0usize;
                        while let Ok((nt, nb)) = rx.try_recv() {
                            t = nt;
                            b = nb;
                            skipped += 1;
                        }
                        if skipped > 0 {
                            b = format!("{b} (+{skipped} more)");
                        }
                        let safe_title = escape_xml(&t);
                        let safe_body = escape_xml(&b);
                        let ps_script = format!(
                            r#"
                            [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
                            [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
                            $xml = New-Object Windows.Data.Xml.Dom.XmlDocument
                            $xml.LoadXml('<toast><visual><binding template="ToastGeneric"><text>{safe_title}</text><text>{safe_body}</text></binding></visual></toast>')
                            $toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
                            [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Mask Download Manager').Show($toast)
                            "#
                        );
                        let mut cmd = std::process::Command::new("powershell.exe");
                        cmd.creation_flags(CREATE_NO_WINDOW);
                        let _ = cmd
                            .args([
                                "-NoProfile",
                                "-NonInteractive",
                                "-WindowStyle",
                                "Hidden",
                                "-Command",
                                &ps_script,
                            ])
                            .output();
                    }
                });
            tx
        });
        let _ = tx.send((title, body));
    }
}

#[cfg(windows)]
fn escape_xml(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
