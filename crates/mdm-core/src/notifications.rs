use std::sync::OnceLock;

use mdm_models::AppEvent;

use crate::events::EventBus;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// Dispatches both an in-app notification banner and (when enabled) a native Windows toast
/// via a serialized single-worker queue so burst completions never spawn concurrent shells.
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
        static TOAST_TX: OnceLock<tokio::sync::mpsc::UnboundedSender<(String, String)>> =
            OnceLock::new();
        let tx = TOAST_TX.get_or_init(|| {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
            tokio::spawn(async move {
                while let Some((mut t, mut b)) = rx.recv().await {
                    // Drain burst backlog so only the latest toast fires if many finish at once.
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
                    let mut cmd = tokio::process::Command::new("powershell.exe");
                    cmd.creation_flags(CREATE_NO_WINDOW);
                    let _ = cmd
                        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &ps_script])
                        .output()
                        .await;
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
