// TLS 信任配置：系统信任库 + 自定义 CA + 客户端证书 + trusted-host 降级
//
// ureq 默认只信任内置根证书（webpki-roots），企业 MITM 代理或私有 CA 的索引源因此连不上，
// pip 走系统信任库所以能连。这里自建 rustls ClientConfig 换成系统信任库
// （rustls-platform-verifier），并叠加 --cert 追加 CA、--client-cert 做 mTLS、
// trusted_hosts 命中的主机跳过证书校验（打印 unverified 警告）。
// file:// 本地索引与 --no-index 不建 HTTPS 连接，不受这里影响。

use crate::core::error::{Result, RipError};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{ring, CryptoProvider};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, DigitallySignedStruct, Error as TlsErr, RootCertStore, SignatureScheme,
};
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// TLS 相关选项：默认全空时用 ureq 自己的信任配置
#[derive(Debug, Clone, Default)]
pub struct TlsOptions {
    /// --cert：PEM CA 包，追加进信任根（与系统信任库并用）
    pub ca_cert: Option<PathBuf>,
    /// --client-cert：PEM 客户端证书链（私钥可在同文件或同目录兜底文件里）
    pub client_cert: Option<PathBuf>,
    /// --trusted-host：这些主机跳过证书校验
    pub trusted_hosts: Vec<String>,
}

impl TlsOptions {
    /// 三个选项都空：不需要自建 TLS 配置
    fn idle(&self) -> bool {
        self.ca_cert.is_none() && self.client_cert.is_none() && self.trusted_hosts.is_empty()
    }
}

/// trusted_hosts 命中判断：忽略大小写与端口；条目以 '.' 开头表示后缀匹配
pub fn host_trusted(hosts: &[String], host: &str) -> bool {
    let h = strip_port(host).to_ascii_lowercase();
    if h.is_empty() {
        return false;
    }
    hosts.iter().any(|t| {
        let t = strip_port(t).to_ascii_lowercase();
        match t.strip_prefix('.') {
            Some(d) if !d.is_empty() => h == d || h.ends_with(&format!(".{d}")),
            _ => !t.is_empty() && h == t,
        }
    })
}

/// 去掉 host 上的端口，兼容 [::1]:8443 与裸 IPv6
fn strip_port(s: &str) -> &str {
    let s = s.trim();
    if let Some(r) = s.strip_prefix('[') {
        return r.split_once(']').map(|(h, _)| h).unwrap_or(r);
    }
    if s.matches(':').count() == 1 {
        if let Some((h, p)) = s.rsplit_once(':') {
            if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) {
                return h;
            }
        }
    }
    s
}

/// 单一 crypto provider：ureq 2 只启用 ring feature，这里用同一份
#[allow(deprecated)] // ring 在 rustls 0.23.48 起标记 deprecated（不支持后量子），但仍是 ureq 2 选定的实现
fn prov() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

/// 系统信任库 verifier（进程内只建一次）；平台不可用时 None
fn sys_verifier() -> Option<Arc<dyn ServerCertVerifier>> {
    static V: OnceLock<Option<Arc<dyn ServerCertVerifier>>> = OnceLock::new();
    V.get_or_init(|| {
        rustls_platform_verifier::Verifier::new(prov())
            .ok()
            .map(|v| Arc::new(v) as Arc<dyn ServerCertVerifier>)
    })
    .clone()
}

/// 系统信任库是否可用；false 时只剩内置根证书可依赖
pub fn platform_verifier_available() -> bool {
    sys_verifier().is_some()
}

/// 默认安全配置：系统信任库。不可用时返回 None，调用方保持 ureq 内置根
pub fn default_config() -> Option<Arc<ClientConfig>> {
    static C: OnceLock<Option<Arc<ClientConfig>>> = OnceLock::new();
    C.get_or_init(|| {
        let base = sys_verifier()?;
        build(base, None, None, Vec::new()).ok()
    })
    .clone()
}

/// 构造 rustls ClientConfig；选项全空时返回 None，省掉一次系统根加载
pub fn client_config(o: &TlsOptions) -> Result<Option<Arc<ClientConfig>>> {
    if o.idle() {
        return Ok(None);
    }
    let base = match sys_verifier() {
        Some(v) => v,
        None => {
            eprintln!("WARNING: system trust store unavailable, using bundled root certificates");
            bundled()?
        }
    };
    let extra = match &o.ca_cert {
        Some(p) => {
            let cas = read_certs(p)?;
            if cas.is_empty() {
                return Err(RipError::Msg(format!(
                    "ERROR: no CERTIFICATE found in {}",
                    p.display()
                )));
            }
            Some(extra_verifier(&cas)?)
        }
        None => None,
    };
    let auth = match &o.client_cert {
        Some(p) => Some(client_auth(p)?),
        None => None,
    };
    Ok(Some(build(base, extra, auth, o.trusted_hosts.clone())?))
}

/// 组 ClientConfig：自定义 verifier + 可选客户端证书
fn build(
    base: Arc<dyn ServerCertVerifier>,
    extra: Option<Arc<WebPkiServerVerifier>>,
    auth: Option<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)>,
    hosts: Vec<String>,
) -> Result<Arc<ClientConfig>> {
    let v = Arc::new(Layered { extra, base, hosts });
    let b = ClientConfig::builder_with_provider(prov())
        .with_safe_default_protocol_versions()
        .map_err(|e| RipError::Msg(format!("ERROR: tls setup failed: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(v);
    let cc = match auth {
        Some((certs, key)) => b
            .with_client_auth_cert(certs, key)
            .map_err(|e| RipError::Msg(format!("ERROR: bad client certificate: {e}")))?,
        None => b.with_no_client_auth(),
    };
    Ok(Arc::new(cc))
}

/// 用自定义 CA 建 WebPKI verifier
fn extra_verifier(cas: &[CertificateDer<'static>]) -> Result<Arc<WebPkiServerVerifier>> {
    let mut roots = RootCertStore::empty();
    for c in cas {
        roots
            .add(c.clone())
            .map_err(|e| RipError::Msg(format!("ERROR: bad CA certificate: {e}")))?;
    }
    webpki(roots)
}

/// 内置根证书（系统信任库不可用时的兜底）
fn bundled() -> Result<Arc<WebPkiServerVerifier>> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    webpki(roots)
}

fn webpki(roots: RootCertStore) -> Result<Arc<WebPkiServerVerifier>> {
    WebPkiServerVerifier::builder_with_provider(Arc::new(roots), prov())
        .build()
        .map_err(|e| RipError::Msg(format!("ERROR: bad trust roots: {e}")))
}

/// 读 PEM 里的全部证书
fn read_certs(p: &Path) -> Result<Vec<CertificateDer<'static>>> {
    let f = fs::File::open(p)
        .map_err(|e| RipError::Msg(format!("ERROR: cannot read {}: {e}", p.display())))?;
    let mut r = BufReader::new(f);
    let mut out = Vec::new();
    for c in rustls_pemfile::certs(&mut r) {
        out.push(c.map_err(|e| RipError::Msg(format!("ERROR: bad PEM in {}: {e}", p.display())))?);
    }
    Ok(out)
}

/// 读 PEM 里的第一个私钥
fn read_key(p: &Path) -> Option<PrivateKeyDer<'static>> {
    let f = fs::File::open(p).ok()?;
    let mut r = BufReader::new(f);
    rustls_pemfile::private_key(&mut r).ok().flatten()
}

/// 私钥兜底：同目录同名 .key 与 <stem>-key.pem
fn key_beside(p: &Path) -> Option<PrivateKeyDer<'static>> {
    let mut cands = vec![p.with_extension("key")];
    if let Some(s) = p.file_stem().and_then(|s| s.to_str()) {
        cands.push(p.with_file_name(format!("{s}-key.pem")));
    }
    cands
        .into_iter()
        .filter(|c| c.as_path() != p)
        .find_map(|c| read_key(&c))
}

/// 客户端证书：文件里要有证书；私钥同文件或同目录兜底文件
fn client_auth(p: &Path) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let certs = read_certs(p)?;
    if certs.is_empty() {
        return Err(RipError::Msg(format!(
            "ERROR: no CERTIFICATE found in {}",
            p.display()
        )));
    }
    match read_key(p).or_else(|| key_beside(p)) {
        Some(k) => Ok((certs, k)),
        None => Err(RipError::Msg(format!(
            "ERROR: no PRIVATE KEY found in {}",
            p.display()
        ))),
    }
}

/// 分层校验：自定义 CA 或系统信任库任一通过即可；trusted_hosts 命中直接通过
#[derive(Debug)]
struct Layered {
    extra: Option<Arc<WebPkiServerVerifier>>,
    base: Arc<dyn ServerCertVerifier>,
    hosts: Vec<String>,
}

impl ServerCertVerifier for Layered {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, TlsErr> {
        let host = server_name.to_str().to_string();
        if host_trusted(&self.hosts, &host) {
            eprintln!(
                "WARNING: {host} is being served with an unverified certificate (--trusted-host)"
            );
            return Ok(ServerCertVerified::assertion());
        }
        if let Some(v) = &self.extra {
            if v.verify_server_cert(end_entity, intermediates, server_name, ocsp, now)
                .is_ok()
            {
                return Ok(ServerCertVerified::assertion());
            }
        }
        self.base
            .verify_server_cert(end_entity, intermediates, server_name, ocsp, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsErr> {
        match self.base.verify_tls12_signature(message, cert, dss) {
            Ok(v) => Ok(v),
            Err(e) => match &self.extra {
                Some(x) => x.verify_tls12_signature(message, cert, dss),
                None => Err(e),
            },
        }
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, TlsErr> {
        match self.base.verify_tls13_signature(message, cert, dss) {
            Ok(v) => Ok(v),
            Err(e) => match &self.extra {
                Some(x) => x.verify_tls13_signature(message, cert, dss),
                None => Err(e),
            },
        }
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        let mut v = self.base.supported_verify_schemes();
        if let Some(x) = &self.extra {
            for s in x.supported_verify_schemes() {
                if !v.contains(&s) {
                    v.push(s);
                }
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试专用自签 CA（对应私钥不入库），仅用于 PEM 解析
    const TEST_CA: &str = "-----BEGIN CERTIFICATE-----
MIIBezCCASCgAwIBAgIUbSeG/mrdwzs8uR+RlpmOyQGtwi0wCgYIKoZIzj0EAwIw
GzEZMBcGA1UEAwwQcmlwIHRlc3Qgcm9vdCBDQTAeFw0yNjEyMDgwNTEzMTdaFw0z
NjEyMDYwNTEzMTdaMBsxGTAXBgNVBAMMEHJpcCB0ZXN0IHJvb3QgQ0EwWTATBgcq
hkjOPQIBBggqhkjOPQMBBwNCAASrtGRowhU70/LgDVvdJS16gPqWgWcUijXmZTSe
qD8DwDkc9uiqJmvd2C2h9A/UFH42l8EaaDqernk+RXkgn3ljo0IwQDAPBgNVHRMB
Af8EBTADAQH/MA4GA1UdDwEB/wQEAwIBBjAdBgNVHQ4EFgQUhDP6qzHJVpMJ0Dj2
wR/CdfB3RK8wCgYIKoZIzj0EAwIDSQAwRgIhALzHVQ942bBfYnm9+jkd984w/Ti4
GYSXYuddb5TZTnsGAiEAjvY4Dee93+WFZSyDQfcOYyW+BWJWS63ummwMChcE1BA=
-----END CERTIFICATE-----
";

    /// 测试用私钥 PEM（不参与真实签名验证）
    const TEST_KEY: &str = "-----BEGIN PRIVATE KEY-----
AAAA
-----END PRIVATE KEY-----
";

    fn tmp(name: &str, body: &str) -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join(name);
        fs::write(&p, body).unwrap();
        (t, p)
    }

    #[test]
    fn idle_options_no_config() {
        let o = TlsOptions::default();
        assert!(o.ca_cert.is_none() && o.client_cert.is_none() && o.trusted_hosts.is_empty());
        assert!(client_config(&o).unwrap().is_none());
    }

    #[test]
    fn ca_only_config_builds() {
        let (_t, p) = tmp("ca.pem", TEST_CA);
        let o = TlsOptions {
            ca_cert: Some(p),
            ..Default::default()
        };
        assert!(client_config(&o).unwrap().is_some());
    }

    #[test]
    fn ca_file_without_ca_is_error() {
        let (_t, p) = tmp("ca.pem", "not a pem\n");
        let o = TlsOptions {
            ca_cert: Some(p),
            ..Default::default()
        };
        let e = client_config(&o).unwrap_err().to_string();
        assert!(e.contains("no CERTIFICATE"), "{e}");
    }

    #[test]
    fn client_cert_and_key_in_one_file() {
        let body = format!("{TEST_CA}{TEST_KEY}");
        let (_t, p) = tmp("client.pem", &body);
        assert!(client_auth(&p).is_ok());
    }

    #[test]
    fn client_cert_uses_sibling_key() {
        let t = tempfile::tempdir().unwrap();
        let cert = t.path().join("client.pem");
        fs::write(&cert, TEST_CA).unwrap();
        fs::write(t.path().join("client.key"), TEST_KEY).unwrap();
        assert!(client_auth(&cert).is_ok());

        // <stem>-key.pem 兜底
        let cert2 = t.path().join("machine.pem");
        fs::write(&cert2, TEST_CA).unwrap();
        fs::write(t.path().join("machine-key.pem"), TEST_KEY).unwrap();
        assert!(client_auth(&cert2).is_ok());
    }

    #[test]
    fn client_cert_without_key_is_error() {
        let (_t, p) = tmp("client.pem", TEST_CA);
        let e = client_auth(&p).unwrap_err().to_string();
        assert!(e.contains("no PRIVATE KEY"), "{e}");

        let (_t2, p2) = tmp("client.pem", TEST_KEY);
        let e2 = client_auth(&p2).unwrap_err().to_string();
        assert!(e2.contains("no CERTIFICATE"), "{e2}");
    }

    #[test]
    fn trusted_host_match_rules() {
        let hosts = vec!["127.0.0.1".to_string(), "Example.COM:8443".to_string()];
        assert!(host_trusted(&hosts, "127.0.0.1"));
        assert!(host_trusted(&hosts, "127.0.0.1:8443"));
        assert!(host_trusted(&hosts, "example.com"));
        assert!(host_trusted(&hosts, "EXAMPLE.com:443"));
        assert!(!host_trusted(&hosts, "127.0.0.2"));
        assert!(!host_trusted(&hosts, "example.com.evil.test"));
        assert!(!host_trusted(&[], "example.com"));
        assert!(!host_trusted(&["".to_string()], "example.com"));

        let w = vec![".example.com".to_string(), "[::1]:8443".to_string()];
        assert!(host_trusted(&w, "a.example.com"));
        assert!(host_trusted(&w, "example.com"));
        assert!(!host_trusted(&w, "xexample.com"));
        assert!(host_trusted(&w, "::1"));
        assert!(host_trusted(&w, "[::1]:8443"));
    }
}
