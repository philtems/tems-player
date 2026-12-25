use crate::error::{Error, Result};
use reqwest::header::{AUTHORIZATION, COOKIE};
use reqwest::RequestBuilder;
use sha1::{Digest, Sha1};
use std::fmt::Write as _;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

/// Cookie-based YouTube authentication.
///
/// Accepts either a raw `Cookie` header value or a Netscape `cookies.txt` file
/// (as exported by browser extensions). For domains exposing `SAPISID` /
/// `__Secure-3PAPISID`, a per-origin `SAPISIDHASH` `Authorization` header is
/// generated automatically for InnerTube requests.
#[derive(Debug, Clone, Default)]
pub struct Auth {
    cookies: Vec<CookieEntry>,
}

#[derive(Debug, Clone)]
struct CookieEntry {
    domain: String,
    name: String,
    value: String,
}

impl Auth {
    /// Builds authentication from a raw `Cookie` header value.
    pub fn from_cookie_header(header: &str) -> Self {
        let mut cookies = Vec::new();
        for part in header.split(';') {
            let Some((name, value)) = part.trim().split_once('=') else {
                continue;
            };
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            cookies.push(CookieEntry {
                domain: "youtube.com".to_string(),
                name: name.to_string(),
                value: value.trim().to_string(),
            });
        }
        Self { cookies }
    }

    /// Builds authentication from the contents of a Netscape `cookies.txt` file.
    pub fn from_netscape(content: &str) -> Result<Self> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        let mut cookies = Vec::new();

        for raw_line in content.lines() {
            let line = raw_line.trim_end_matches('\r');
            if line.trim().is_empty() {
                continue;
            }
            let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
            if line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() < 7 {
                continue;
            }
            let domain = fields[0]
                .trim()
                .trim_start_matches('.')
                .to_ascii_lowercase();
            if domain.is_empty() {
                continue;
            }
            let expires: u64 = fields[4].trim().parse().unwrap_or(0);
            if expires > 0 && expires < now {
                continue;
            }
            let name = fields[5].trim();
            if name.is_empty() {
                continue;
            }
            cookies.push(CookieEntry {
                domain,
                name: name.to_string(),
                value: fields[6].trim().to_string(),
            });
        }

        if cookies.is_empty() {
            return Err(Error::InvalidCookies(
                "no valid cookie found in Netscape cookie file".to_string(),
            ));
        }
        Ok(Self { cookies })
    }

    /// Builds authentication by reading a Netscape `cookies.txt` file.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self> {
        let content = std::fs::read_to_string(path)?;
        Self::from_netscape(&content)
    }

    /// Serializes the cookies to the Netscape `cookies.txt` format.
    pub fn to_netscape(&self) -> String {
        let mut output = String::from("# Netscape HTTP Cookie File\n");
        for cookie in &self.cookies {
            let domain = if cookie.domain.starts_with('.') {
                cookie.domain.clone()
            } else {
                format!(".{}", cookie.domain)
            };
            let _ = writeln!(
                output,
                "{domain}\tTRUE\t/\tFALSE\t0\t{}\t{}",
                cookie.name, cookie.value
            );
        }
        output
    }

    /// Writes the cookies to a Netscape `cookies.txt` file with restrictive
    /// permissions (`0600` on Unix).
    pub fn save_to_file(&self, path: impl AsRef<Path>) -> Result<()> {
        use std::io::Write as _;

        let path = path.as_ref();
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path)?;
        file.write_all(self.to_netscape().as_bytes())?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    /// Merges other cookies into this authentication context.
    pub fn extend(&mut self, other: Auth) {
        self.cookies.extend(other.cookies);
    }

    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    /// Indicates whether a `SAPISID`-like cookie is available to authenticate
    /// InnerTube requests.
    pub fn has_sapisid(&self) -> bool {
        self.sapisid().is_some()
    }

    fn sapisid(&self) -> Option<&str> {
        self.cookie_value("SAPISID")
            .or_else(|| self.cookie_value("__Secure-3PAPISID"))
    }

    fn cookie_value(&self, name: &str) -> Option<&str> {
        self.cookies
            .iter()
            .find(|cookie| {
                cookie.name == name
                    && (cookie.domain == "youtube.com" || cookie.domain.ends_with(".youtube.com"))
            })
            .map(|cookie| cookie.value.as_str())
    }

    fn cookie_header(&self, origin: &str) -> Option<String> {
        let host = Url::parse(origin)
            .ok()
            .and_then(|url| url.host_str().map(str::to_ascii_lowercase))?;
        let values: Vec<String> = self
            .cookies
            .iter()
            .filter(|cookie| domain_matches(&cookie.domain, &host))
            .map(|cookie| format!("{}={}", cookie.name, cookie.value))
            .collect();
        if values.is_empty() {
            None
        } else {
            Some(values.join("; "))
        }
    }

    fn authorization_header_at(&self, origin: &str, timestamp: u64) -> Option<String> {
        let sapisid = self.sapisid()?;
        let mut hasher = Sha1::new();
        hasher.update(format!("{timestamp} {sapisid} {origin}").as_bytes());
        let digest = hasher.finalize();
        let mut hash = String::with_capacity(40);
        for byte in digest {
            let _ = write!(&mut hash, "{byte:02x}");
        }
        Some(format!("SAPISIDHASH {timestamp}_{hash}"))
    }

    fn authorization_header(&self, origin: &str) -> Option<String> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        self.authorization_header_at(origin, timestamp)
    }

    /// Applies cookie and authentication headers to an InnerTube request.
    pub(crate) fn apply(&self, mut builder: RequestBuilder, origin: &str) -> RequestBuilder {
        if let Some(cookie) = self.cookie_header(origin) {
            builder = builder.header(COOKIE, cookie);
        }
        if let Some(authorization) = self.authorization_header(origin) {
            builder = builder
                .header(AUTHORIZATION, authorization)
                .header("X-Origin", origin)
                .header("X-Goog-AuthUser", "0");
        }
        builder
    }
}

fn domain_matches(domain: &str, host: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_raw_cookie_header_and_generates_sapisidhash() {
        let auth = Auth::from_cookie_header("SAPISID=abc123; __Secure-3PSID=xyz; PREF=hl=fr");
        assert!(auth.has_sapisid());
        assert_eq!(
            auth.cookie_header("https://www.youtube.com").as_deref(),
            Some("SAPISID=abc123; __Secure-3PSID=xyz; PREF=hl=fr")
        );
        let authorization = auth
            .authorization_header_at("https://www.youtube.com", 1_700_000_000)
            .unwrap();
        // sha1("1700000000 abc123 https://www.youtube.com")
        assert_eq!(
            authorization,
            "SAPISIDHASH 1700000000_9e5071f149fc514366f78b22d1a169786d40ed32"
        );
    }

    #[test]
    fn parses_netscape_cookie_file_and_skips_expired_or_foreign_domains() {
        let content = concat!(
            "# Netscape HTTP Cookie File\n",
            "#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t4102444800\tSAPISID\tsecret\n",
            ".youtube.com\tTRUE\t/\tTRUE\t4102444800\t__Secure-3PSID\tpsid\n",
            ".youtube.com\tTRUE\t/\tTRUE\t1\tOLD\tgone\n",
            ".example.com\tTRUE\t/\tTRUE\t4102444800\tFOREIGN\tvalue\n",
        );
        let auth = Auth::from_netscape(content).unwrap();
        assert!(auth.has_sapisid());
        let header = auth.cookie_header("https://music.youtube.com").unwrap();
        assert!(header.contains("SAPISID=secret"));
        assert!(header.contains("__Secure-3PSID=psid"));
        assert!(!header.contains("OLD"));
        assert!(!header.contains("FOREIGN"));
        assert!(auth.cookie_header("https://www.google.com").is_none());
        assert!(auth
            .authorization_header_at("https://music.youtube.com", 0)
            .is_some());
    }

    #[test]
    fn roundtrips_netscape_cookie_file() {
        let auth = Auth::from_cookie_header("SAPISID=abc123; __Secure-3PSID=xyz");
        let serialized = auth.to_netscape();
        let parsed = Auth::from_netscape(&serialized).unwrap();
        assert!(parsed.has_sapisid());
        assert_eq!(
            parsed.cookie_header("https://www.youtube.com").as_deref(),
            Some("SAPISID=abc123; __Secure-3PSID=xyz")
        );
    }

    #[test]
    fn rejects_empty_cookie_files() {
        assert!(matches!(
            Auth::from_netscape("# only comments\n"),
            Err(Error::InvalidCookies(_))
        ));
    }
}
