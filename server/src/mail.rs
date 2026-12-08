//! إرسال الإيميل عن طريق SMTP (Mailcow على نفس السيرفر).
//!
//! الإعدادات من البيئة: `SMTP_HOST` و`SMTP_PORT` (587، STARTTLS) و`SMTP_USER`
//! و`SMTP_PASS` و`MAIL_FROM`. لو `SMTP_HOST` مش متحدد (تطوير أو اختبار)،
//! الإيميل مابيتبعتش وبيتكتب في اللوج بدل كده.

use lettre::{
    message::{header::ContentType, Mailbox, MultiPart, SinglePart},
    transport::smtp::authentication::Credentials,
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
};

pub struct Mailer {
    transport: Option<AsyncSmtpTransport<Tokio1Executor>>,
    from: Mailbox,
}

impl Mailer {
    pub fn from_env() -> Self {
        let from = std::env::var("MAIL_FROM")
            .unwrap_or_else(|_| "صنعة <no-reply@sanaa.cloud>".into())
            .parse()
            .expect("MAIL_FROM مش مظبوط");
        let transport = std::env::var("SMTP_HOST").ok().filter(|h| !h.is_empty()).map(|host| {
            let port = std::env::var("SMTP_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(587);
            let mut b = AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&host).expect("SMTP_HOST مش مظبوط").port(port);
            if let (Ok(u), Ok(p)) = (std::env::var("SMTP_USER"), std::env::var("SMTP_PASS")) {
                b = b.credentials(Credentials::new(u, p));
            }
            b.build()
        });
        if transport.is_none() {
            tracing::warn!("SMTP_HOST مش متحدد — الإيميلات هتتكتب في اللوج بس");
        }
        Self { transport, from }
    }

    pub async fn send(&self, to: &str, subject: &str, text: String, html: String) {
        let Some(transport) = &self.transport else {
            tracing::warn!(to, subject, "إيميل (مابيتبعتش): {text}");
            return;
        };
        let to: Mailbox = match to.parse() {
            Ok(m) => m,
            Err(e) => return tracing::error!("إيميل مش مظبوط {to}: {e}"),
        };
        let msg = Message::builder()
            .from(self.from.clone())
            .to(to)
            .subject(subject)
            .multipart(
                MultiPart::alternative()
                    .singlepart(SinglePart::builder().header(ContentType::TEXT_PLAIN).body(text))
                    .singlepart(SinglePart::builder().header(ContentType::TEXT_HTML).body(html)),
            );
        match msg {
            Ok(m) => {
                if let Err(e) = transport.send(m).await {
                    tracing::error!("الإيميل مااتبعتش: {e}");
                }
            }
            Err(e) => tracing::error!("الإيميل مااتبناش: {e}"),
        }
    }
}
