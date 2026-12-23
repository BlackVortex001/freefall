"""On Windows, connections also trust the authorities Windows trusts (an
antivirus that inspects HTTPS), and nothing else: the check stays on."""

import shutil
import ssl
import subprocess
from types import SimpleNamespace

import pytest

from freefall import config

HOST = "api.openai.com"


@pytest.fixture(scope="module")
def inspected(tmp_path_factory):
    """A server certificate for HOST signed by a local authority without the
    extensions Python 3.13 wants, as antivirus programs make them."""
    if not shutil.which("openssl"):
        pytest.skip("needs openssl")
    d = tmp_path_factory.mktemp("tls")

    def run(*args):
        subprocess.run(["openssl", *args], cwd=d, check=True, capture_output=True)

    (d / "ca.cnf").write_text(
        "[req]\ndistinguished_name=dn\nx509_extensions=v3\nprompt=no\n[dn]\nCN=Antivirus Root\n"
        "[v3]\nbasicConstraints=CA:TRUE\nsubjectKeyIdentifier=none\nauthorityKeyIdentifier=none\n"
    )
    (d / "leaf.cnf").write_text(f"subjectAltName=DNS:{HOST}\nauthorityKeyIdentifier=none\n")
    new = ("-newkey", "rsa:2048", "-nodes", "-keyout")
    run("req", "-x509", *new, "ca.key", "-out", "ca.pem", "-days", "2", "-config", "ca.cnf")
    run("req", *new, "leaf.key", "-out", "leaf.csr", "-subj", f"/CN={HOST}")
    sign = ("-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "2", "-extfile", "leaf.cnf")
    run("x509", "-req", "-in", "leaf.csr", *sign, "-out", "leaf.pem")
    server = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    server.load_cert_chain(d / "leaf.pem", d / "leaf.key")
    return server, ssl.PEM_cert_to_DER_cert((d / "ca.pem").read_text())


def windows(monkeypatch, *store, blocked=()):
    stores = {"ROOT": list(store), "Disallowed": [(der, "x509_asn", True) for der in blocked]}
    for name in ("SSL_CERT_FILE", "SSL_CERT_DIR"):
        monkeypatch.delenv(name, raising=False)
    monkeypatch.setattr(config, "sys", SimpleNamespace(platform="win32"))
    monkeypatch.setattr(ssl, "enum_certificates", stores.__getitem__, raising=False)


def shake(server, client, host=HOST):
    a, b = ssl.MemoryBIO(), ssl.MemoryBIO()
    c = client.wrap_bio(a, b, server_hostname=host)
    s = server.wrap_bio(b, a, server_side=True)
    for _ in range(4):
        for side in (c, s):
            try:
                side.do_handshake()
            except ssl.SSLWantReadError:
                pass


def test_an_authority_windows_trusts_is_accepted_past_a_malformed_one(monkeypatch, inspected):
    server, ca = inspected
    windows(monkeypatch, (b"broken", "x509_asn", True), (ca, "x509_asn", True))
    ctx = config.http_verify()
    shake(server, ctx)
    assert ctx.verify_mode == ssl.CERT_REQUIRED and ctx.check_hostname
    with pytest.raises(ssl.SSLCertVerificationError, match="[Hh]ostname"):
        shake(server, config.tls_context(), "example.com")


def test_an_authority_windows_does_not_trust_for_servers_is_refused(monkeypatch, inspected):
    server, ca = inspected
    email_only = {"1.3.6.1.5.5.7.3.4"}
    for store in ((), ((ca, "x509_asn", email_only),)):
        windows(monkeypatch, *store)
        with pytest.raises(ssl.SSLCertVerificationError):
            shake(server, config.tls_context())
    windows(monkeypatch, (ca, "x509_asn", True), blocked=[ca])
    with pytest.raises(ssl.SSLCertVerificationError):
        shake(server, config.tls_context())


def test_authorities_the_person_named_are_kept(monkeypatch):
    windows(monkeypatch)
    monkeypatch.setenv("SSL_CERT_FILE", "mine.pem")
    assert config.http_verify() is True


def test_off_windows_nothing_changes(monkeypatch):
    monkeypatch.setattr(config, "sys", SimpleNamespace(platform="darwin"))
    assert config.http_verify() is True
    assert config.tls_context().verify_flags & ssl.VERIFY_X509_STRICT
