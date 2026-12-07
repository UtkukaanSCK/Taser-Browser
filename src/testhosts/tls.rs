//! A TLS server for the self-test's test hosts, on Windows' own SChannel:
//! the project takes no TLS crate, and this code exists in the self-test
//! build only.
//!
//! An `Identity` is a throw-away key and a self-signed certificate made at
//! start-up. The certificate is never written anywhere or put in a
//! certificate store, and the key is removed at the end of a run. The browser
//! is told to trust that one public key (`spki_sha256`) and no other
//! (`--ignore-certificate-errors-spki-list`), so a second `Identity` serves
//! as "a certificate nobody trusts".
//!
//! The keys are named after the process that made them, so two processes
//! (a unit test beside a self-test) never share one, and a key a killed
//! process left is found by its name and removed by the next start
//! (`remove_stale_keys`).

use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, SEC_E_INCOMPLETE_MESSAGE, SEC_E_OK, SEC_I_CONTEXT_EXPIRED,
    SEC_I_CONTINUE_NEEDED,
};
use windows::Win32::Security::Authentication::Identity::{
    ASC_REQ_ALLOCATE_MEMORY, ASC_REQ_CONFIDENTIALITY, ASC_REQ_EXTENDED_ERROR, ASC_REQ_REPLAY_DETECT,
    ASC_REQ_SEQUENCE_DETECT, ASC_REQ_STREAM, AcceptSecurityContext, AcquireCredentialsHandleW, ApplyControlToken,
    DecryptMessage, DeleteSecurityContext, EncryptMessage, FreeContextBuffer, FreeCredentialsHandle,
    QueryContextAttributesW, SCH_CRED_NO_SYSTEM_MAPPER, SCH_USE_STRONG_CRYPTO, SCHANNEL_CRED, SCHANNEL_CRED_VERSION,
    SCHANNEL_SHUTDOWN, SECBUFFER_DATA, SECBUFFER_EMPTY, SECBUFFER_EXTRA, SECBUFFER_STREAM_HEADER,
    SECBUFFER_STREAM_TRAILER, SECBUFFER_TOKEN, SECBUFFER_VERSION, SECPKG_ATTR_STREAM_SIZES, SECPKG_CRED_INBOUND,
    SP_PROT_TLS1_2_SERVER, SecBuffer, SecBufferDesc, SecPkgContext_StreamSizes, UNISP_NAME_W,
};
use windows::Win32::Security::Credentials::SecHandle;
use windows::Win32::Security::Cryptography::{
    BCRYPT_ECDSA_P256_ALGORITHM, CALG_SHA_256, CERT_CONTEXT, CERT_CREATE_SELFSIGN_FLAGS, CERT_KEY_SPEC,
    CERT_X500_NAME_STR, CRYPT_ALGORITHM_IDENTIFIER, CRYPT_INTEGER_BLOB, CRYPT_KEY_FLAGS, CRYPT_KEY_PROV_INFO,
    CertCreateSelfSignCertificate, CertFreeCertificateContext, CertStrToNameW, CryptHashPublicKeyInfo,
    HCRYPTPROV_OR_NCRYPT_KEY_HANDLE, NCRYPT_EXPORT_POLICY_PROPERTY, NCRYPT_FLAGS, NCRYPT_HANDLE, NCRYPT_KEY_HANDLE,
    NCRYPT_OVERWRITE_KEY_FLAG, NCRYPT_PROV_HANDLE, NCRYPT_SILENT_FLAG, NCryptCreatePersistedKey, NCryptDeleteKey,
    NCryptEnumKeys, NCryptFinalizeKey, NCryptFreeBuffer, NCryptFreeObject, NCryptKeyName, NCryptOpenKey,
    NCryptOpenStorageProvider, NCryptSetProperty, X509_ASN_ENCODING, szOID_ECDSA_SHA256,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::core::PCWSTR;

use super::arm;

/// The provider that holds the keys: the software one, in the user's store.
const KSP: &str = "Microsoft Software Key Storage Provider";

/// Every key of ours starts with this, then the process id, then the
/// certificate's name.
const KEY_PREFIX: &str = "TaserSelftest-";

/// The most a handshake may take in before it is given up (a real
/// ClientHello is a few hundred bytes).
const HANDSHAKE_MAX: usize = 64 * 1024;

/// How long the close alert of a connection may take.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// The most keys one sweep looks at, and removes.
const SWEEP_MAX: usize = 4096;

/// What `GetExitCodeProcess` says of a process that has not ended.
const STILL_ACTIVE: u32 = 259;

fn win(what: &str, e: windows::core::Error) -> io::Error {
    io::Error::other(format!("{what}: {e}"))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The name this process gives the key of the certificate `common_name`.
fn key_name(common_name: &str) -> String {
    format!("{KEY_PREFIX}{}-{common_name}", std::process::id())
}

/// The process that made the key called `name`, if it is one of ours.
fn key_owner(name: &str) -> Option<u32> {
    name.strip_prefix(KEY_PREFIX)?.split_once('-')?.0.parse().ok()
}

/// Whether process `pid` is running. One that cannot be asked about (access
/// denied) counts as running: its keys are left alone.
fn process_alive(pid: u32) -> bool {
    // SAFETY: the handle OpenProcess returns is used for one call and
    // closed here; the exit code goes to a local.
    unsafe {
        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(process) => {
                let mut code = 0u32;
                let alive = match GetExitCodeProcess(process, &mut code) {
                    Ok(()) => code == STILL_ACTIVE,
                    Err(_) => true,
                };
                let _ = CloseHandle(process);
                alive
            }
            Err(e) => e.code() != ERROR_INVALID_PARAMETER.to_hresult(),
        }
    }
}

/// An open handle to the key storage provider, freed when dropped.
struct Provider(NCRYPT_PROV_HANDLE);

impl Provider {
    fn open() -> io::Result<Self> {
        let name = wide(KSP);
        let mut provider = NCRYPT_PROV_HANDLE::default();
        // SAFETY: `provider` is a local that receives the handle; `name`
        // is NUL-terminated and outlives the call.
        unsafe { NCryptOpenStorageProvider(&mut provider, PCWSTR(name.as_ptr()), 0) }
            .map_err(|e| win("NCryptOpenStorageProvider", e))?;
        Ok(Self(provider))
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        // SAFETY: the handle came from `open` and is freed here, once.
        let _ = unsafe { NCryptFreeObject(NCRYPT_HANDLE(self.0.0)) };
    }
}

/// A new, finalized P-256 key called `name` (NUL-terminated) in `provider`,
/// which cannot be exported. A key of that name that exists is replaced.
fn create_key(provider: &Provider, name: &[u16]) -> io::Result<NCRYPT_KEY_HANDLE> {
    let mut key = NCRYPT_KEY_HANDLE::default();
    // SAFETY: `key` is a local that receives the handle, `name` is
    // NUL-terminated and outlives the calls, and the property value is a
    // local array. A key that is not finalized is deleted (which frees its
    // handle), so none is left half made.
    unsafe {
        NCryptCreatePersistedKey(
            provider.0,
            &mut key,
            BCRYPT_ECDSA_P256_ALGORITHM,
            PCWSTR(name.as_ptr()),
            Default::default(),
            NCRYPT_OVERWRITE_KEY_FLAG,
        )
        .map_err(|e| win("NCryptCreatePersistedKey", e))?;
        // Nothing but SChannel, through the key store, may use this key.
        let sealed = NCryptSetProperty(
            NCRYPT_HANDLE(key.0),
            NCRYPT_EXPORT_POLICY_PROPERTY,
            &0u32.to_le_bytes(),
            NCRYPT_FLAGS(0),
        )
        .map_err(|e| win("NCryptSetProperty (export policy)", e))
        .and_then(|()| NCryptFinalizeKey(key, NCRYPT_FLAGS(0)).map_err(|e| win("NCryptFinalizeKey", e)));
        if let Err(e) = sealed {
            let _ = NCryptDeleteKey(key, 0);
            return Err(e);
        }
    }
    Ok(key)
}

/// The key called `name` (NUL-terminated) in `provider`, if there is one.
fn open_key(provider: &Provider, name: &[u16]) -> Option<NCRYPT_KEY_HANDLE> {
    let mut key = NCRYPT_KEY_HANDLE::default();
    // SAFETY: `key` is a local that receives the handle; `name` is
    // NUL-terminated and outlives the call.
    unsafe { NCryptOpenKey(provider.0, &mut key, PCWSTR(name.as_ptr()), CERT_KEY_SPEC(0), NCRYPT_SILENT_FLAG) }
        .ok()
        .map(|()| key)
}

/// Removes the keys that processes which have ended left in the user's key
/// store (a self-test that was killed), and no others: a key of a process
/// that is running, this one too, stays. Best effort; at most `SWEEP_MAX`
/// keys are looked at, so a store full of other keys costs a bounded time.
pub fn remove_stale_keys() {
    let Ok(provider) = Provider::open() else { return };
    let mut stale: Vec<String> = Vec::new();
    let mut state: *mut c_void = std::ptr::null_mut();
    for _ in 0..SWEEP_MAX {
        let mut item: *mut NCryptKeyName = std::ptr::null_mut();
        // SAFETY: both out pointers are locals; `state` is null at the
        // first call and NCrypt's own afterwards.
        let more = unsafe { NCryptEnumKeys(provider.0, PCWSTR::null(), &mut item, &mut state, NCRYPT_SILENT_FLAG) };
        if more.is_err() || item.is_null() {
            break;
        }
        // SAFETY: `item` is a NCryptKeyName NCrypt allocated, with a
        // NUL-terminated name; it is freed once, after the name is copied.
        let name = unsafe { (*item).pszName.to_string() };
        // SAFETY: as above, a buffer NCryptEnumKeys returned.
        let _ = unsafe { NCryptFreeBuffer(item.cast()) };
        if let Ok(name) = name
            && key_owner(&name).is_some_and(|pid| !process_alive(pid))
        {
            stale.push(name);
        }
    }
    if !state.is_null() {
        // SAFETY: the enumeration state NCrypt allocated, freed once.
        let _ = unsafe { NCryptFreeBuffer(state) };
    }
    for name in stale {
        // The key is deleted after the enumeration, not while it runs.
        if let Some(key) = open_key(&provider, &wide(&name)) {
            // SAFETY: the handle was just opened; deleting frees it.
            let _ = unsafe { NCryptDeleteKey(key, 0) };
        }
    }
}

/// A server certificate with its key, and the SChannel credential made
/// from them. The key is removed by `delete_key` or when the identity is
/// dropped; the credential is freed when the last reference to the identity
/// is gone, so a connection that still holds the identity never sees it
/// freed (`accept` takes an `Arc`).
pub struct Identity {
    cred: SecHandle,
    key: NCRYPT_KEY_HANDLE,
    /// Whether the key is deleted (so that it is, once).
    deleted: AtomicBool,
    /// SHA-256 of the certificate's SubjectPublicKeyInfo, the form Chromium's
    /// `--ignore-certificate-errors-spki-list` takes (base64 of these bytes).
    pub spki_sha256: [u8; 32],
    /// The provider the key came from, freed after the key.
    _provider: Provider,
}

impl Identity {
    /// A new P-256 key and a certificate for `common_name`, signed by itself.
    ///
    /// The key has a name (`TaserSelftest-<process id>-<common_name>`), so
    /// it is saved in the user's key store: SChannel does not find an
    /// unnamed, in-memory key (`No credentials are available`). It cannot
    /// be exported. `delete_key` removes it at the end of a run, and
    /// `remove_stale_keys` the ones a killed process left.
    pub fn new(common_name: &str) -> io::Result<Self> {
        let subject_name = wide(&format!("CN={common_name}"));
        let mut container = wide(&key_name(common_name));
        let mut provider_name = wide(KSP);
        let provider = Provider::open()?;
        let key = create_key(&provider, &container)?;
        // SAFETY: `key` is the finalized key just made, called `container`
        // in the provider `provider_name`, both of which outlive the call.
        match unsafe { Self::certificate(key, &subject_name, &mut container, &mut provider_name) } {
            Ok((cred, spki_sha256)) => {
                Ok(Self { cred, key, deleted: AtomicBool::new(false), spki_sha256, _provider: provider })
            }
            Err(e) => {
                // Not left in the key store (this frees the handle too).
                // SAFETY: `key` is open and is deleted once, here.
                let _ = unsafe { NCryptDeleteKey(key, 0) };
                Err(e)
            }
        }
    }

    /// The certificate for `key`, which is named `key_name` in the provider
    /// `provider_name`, and the credential that serves it, with the hash of
    /// its public key. The certificate is kept for the life of the process,
    /// on purpose: the credential reads the key through it.
    ///
    /// # Safety
    /// `key` is a finalized key of that name.
    unsafe fn certificate(
        key: NCRYPT_KEY_HANDLE,
        subject_name: &[u16],
        key_name: &mut [u16],
        provider_name: &mut [u16],
    ) -> io::Result<(SecHandle, [u8; 32])> {
        // SAFETY: as in `new`: pointers to locals or to the arguments, which
        // outlive each call.
        unsafe {
            let mut len = 0u32;
            CertStrToNameW(
                X509_ASN_ENCODING,
                PCWSTR(subject_name.as_ptr()),
                CERT_X500_NAME_STR,
                None,
                None,
                &mut len,
                None,
            )
            .map_err(|e| win("CertStrToNameW (size)", e))?;
            let mut encoded = vec![0u8; len as usize];
            CertStrToNameW(
                X509_ASN_ENCODING,
                PCWSTR(subject_name.as_ptr()),
                CERT_X500_NAME_STR,
                None,
                Some(encoded.as_mut_ptr()),
                &mut len,
                None,
            )
            .map_err(|e| win("CertStrToNameW", e))?;
            let subject = CRYPT_INTEGER_BLOB { cbData: len, pbData: encoded.as_mut_ptr() };
            let algorithm = CRYPT_ALGORITHM_IDENTIFIER {
                pszObjId: windows::core::PSTR(szOID_ECDSA_SHA256.0 as *mut u8),
                Parameters: CRYPT_INTEGER_BLOB::default(),
            };
            // Where SChannel finds the key: by name, in the same provider.
            let key_info = CRYPT_KEY_PROV_INFO {
                pwszContainerName: windows::core::PWSTR(key_name.as_mut_ptr()),
                pwszProvName: windows::core::PWSTR(provider_name.as_mut_ptr()),
                dwProvType: 0,
                dwFlags: CRYPT_KEY_FLAGS(0),
                cProvParam: 0,
                rgProvParam: std::ptr::null_mut(),
                dwKeySpec: 0,
            };

            // Valid from now for a year (no times given).
            let cert = CertCreateSelfSignCertificate(
                Some(HCRYPTPROV_OR_NCRYPT_KEY_HANDLE(key.0)),
                &subject,
                CERT_CREATE_SELFSIGN_FLAGS(0),
                Some(&key_info),
                Some(&algorithm),
                None,
                None,
                None,
            );
            if cert.is_null() {
                return Err(win("CertCreateSelfSignCertificate", windows::core::Error::from_thread()));
            }

            // The credential holds the certificate from here on; one that
            // did not come about does not keep it.
            let made = Self::credential(cert);
            if made.is_err() {
                let _ = CertFreeCertificateContext(Some(cert.cast_const()));
            }
            made
        }
    }

    /// The credential that serves `cert`, and the hash of its public key.
    ///
    /// # Safety
    /// `cert` is a certificate context whose key SChannel can find.
    unsafe fn credential(cert: *mut CERT_CONTEXT) -> io::Result<(SecHandle, [u8; 32])> {
        // SAFETY: as in `certificate`; `cert` is valid and `certs` and
        // `auth` are locals that outlive the call that reads them.
        unsafe {
            let mut spki_sha256 = [0u8; 32];
            let mut hashed = spki_sha256.len() as u32;
            CryptHashPublicKeyInfo(
                None,
                CALG_SHA_256,
                0,
                X509_ASN_ENCODING,
                &(*(*cert).pCertInfo).SubjectPublicKeyInfo,
                Some(spki_sha256.as_mut_ptr()),
                &mut hashed,
            )
            .map_err(|e| win("CryptHashPublicKeyInfo", e))?;

            let mut certs = [cert];
            let mut auth = SCHANNEL_CRED {
                dwVersion: SCHANNEL_CRED_VERSION,
                cCreds: 1,
                paCred: certs.as_mut_ptr(),
                grbitEnabledProtocols: SP_PROT_TLS1_2_SERVER,
                dwFlags: SCH_USE_STRONG_CRYPTO | SCH_CRED_NO_SYSTEM_MAPPER,
                ..Default::default()
            };
            let mut cred = SecHandle::default();
            AcquireCredentialsHandleW(
                PCWSTR::null(),
                UNISP_NAME_W,
                SECPKG_CRED_INBOUND,
                None,
                Some((&raw mut auth).cast::<c_void>().cast_const()),
                None,
                None,
                &mut cred,
                None,
            )
            .map_err(|e| win("AcquireCredentialsHandleW", e))?;
            Ok((cred, spki_sha256))
        }
    }

    /// Removes the key from the user's key store: the handshakes after it
    /// fail. The credential stays until the identity is dropped, because a
    /// connection may still be using it. Once; later calls do nothing.
    pub fn delete_key(&self) {
        if self.deleted.swap(true, Ordering::SeqCst) {
            return;
        }
        // SAFETY: the key was made in `new`, and the swap above lets one
        // call through, so it is deleted (and its handle freed) once.
        let _ = unsafe { NCryptDeleteKey(self.key, 0) };
    }

    /// Runs the server side of the handshake on `stream`, which must be done
    /// by `deadline`. Fails if the client gives up (a browser that does not
    /// trust the certificate does). The stream it returns keeps the identity.
    pub fn accept(self: Arc<Self>, mut stream: TcpStream, deadline: Instant) -> io::Result<TlsStream> {
        if self.deleted.load(Ordering::SeqCst) {
            return Err(io::Error::other("the key is deleted"));
        }
        let mut ctx = Context { handle: SecHandle::default(), made: false };
        let mut raw: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 8192];
        let mut need_more = true;
        loop {
            if need_more {
                arm(&stream, deadline)?;
                let n = stream.read(&mut chunk)?;
                if n == 0 {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                raw.extend_from_slice(&chunk[..n]);
                if raw.len() > HANDSHAKE_MAX {
                    return Err(io::Error::other("handshake too long"));
                }
            }
            let mut input = [
                SecBuffer {
                    cbBuffer: raw.len() as u32,
                    BufferType: SECBUFFER_TOKEN,
                    pvBuffer: raw.as_mut_ptr().cast(),
                },
                SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_EMPTY, pvBuffer: std::ptr::null_mut() },
            ];
            let input_desc = SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 2, pBuffers: input.as_mut_ptr() };
            let mut output = [SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_TOKEN, pvBuffer: std::ptr::null_mut() }];
            let mut output_desc =
                SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 1, pBuffers: output.as_mut_ptr() };
            let mut attrs = 0u32;
            let ctx_ptr: *mut SecHandle = &raw mut ctx.handle;
            // SAFETY: the credential lives as long as `self`, which this
            // function holds; both buffer descriptions point at locals that
            // outlive the call; `ctx` is only passed as the existing context
            // once an earlier call made one (`made`). With
            // ASC_REQ_ALLOCATE_MEMORY the output token is SChannel's: it is
            // freed below.
            let status = unsafe {
                AcceptSecurityContext(
                    Some(&self.cred),
                    ctx.made.then_some(ctx_ptr.cast_const()),
                    Some(&input_desc),
                    ASC_REQ_ALLOCATE_MEMORY
                        | ASC_REQ_CONFIDENTIALITY
                        | ASC_REQ_STREAM
                        | ASC_REQ_SEQUENCE_DETECT
                        | ASC_REQ_REPLAY_DETECT
                        | ASC_REQ_EXTENDED_ERROR,
                    0,
                    Some(ctx_ptr),
                    Some(&mut output_desc),
                    &mut attrs,
                    None,
                )
            };
            // A context may exist whatever the status said (a handshake that
            // failed with an alert has one): when the handle was filled in,
            // `ctx` owns it and deletes it on every path out of here.
            if ctx.handle.dwLower != 0 || ctx.handle.dwUpper != 0 {
                ctx.made = true;
            }
            // A token to send, whatever the status (an alert too).
            let token = output[0];
            let sent = if token.cbBuffer > 0 && !token.pvBuffer.is_null() {
                // SAFETY: SChannel says `cbBuffer` bytes at `pvBuffer` are valid.
                let bytes = unsafe { std::slice::from_raw_parts(token.pvBuffer.cast::<u8>(), token.cbBuffer as usize) };
                let sent = arm(&stream, deadline).and_then(|()| stream.write_all(bytes));
                // SAFETY: allocated by SChannel for this call, freed once.
                let _ = unsafe { FreeContextBuffer(token.pvBuffer) };
                sent
            } else {
                Ok(())
            };
            sent?;
            if status == SEC_E_INCOMPLETE_MESSAGE {
                need_more = true;
                continue;
            }
            if status != SEC_E_OK && status != SEC_I_CONTINUE_NEEDED {
                return Err(io::Error::other(format!("AcceptSecurityContext: {status:?}")));
            }
            // Bytes the handshake did not take belong to what follows.
            let extra = if input[1].BufferType == SECBUFFER_EXTRA { input[1].cbBuffer as usize } else { 0 };
            raw.drain(..raw.len() - extra.min(raw.len()));
            if status == SEC_E_OK {
                let mut sizes = SecPkgContext_StreamSizes::default();
                // SAFETY: `ctx` is an established context and `sizes` is the
                // structure this attribute fills.
                let sized =
                    unsafe { QueryContextAttributesW(&ctx.handle, SECPKG_ATTR_STREAM_SIZES, (&raw mut sizes).cast()) };
                sized.map_err(|e| win("QueryContextAttributesW", e))?;
                return Ok(TlsStream {
                    stream,
                    ctx,
                    sizes,
                    raw,
                    plain: Vec::new(),
                    plain_at: 0,
                    eof: false,
                    deadline,
                    identity: self,
                });
            }
            need_more = raw.is_empty();
        }
    }
}

impl Drop for Identity {
    fn drop(&mut self) {
        self.delete_key();
        // SAFETY: the credential was made in `new` and is freed here, once,
        // when the last reference is gone: no connection holds it any more.
        let _ = unsafe { FreeCredentialsHandle(&self.cred) };
    }
}

/// An SChannel security context, deleted when dropped (once it was made).
struct Context {
    handle: SecHandle,
    made: bool,
}

impl Drop for Context {
    fn drop(&mut self) {
        if self.made {
            // SAFETY: `handle` was made by AcceptSecurityContext and is
            // deleted here once.
            let _ = unsafe { DeleteSecurityContext(&self.handle) };
        }
    }
}

/// An accepted connection: reads and writes plain bytes, sends them
/// encrypted. One thread uses one stream.
pub struct TlsStream {
    stream: TcpStream,
    /// Dropped before `identity`: the context goes first.
    ctx: Context,
    sizes: SecPkgContext_StreamSizes,
    /// Received and not decrypted yet.
    raw: Vec<u8>,
    /// Decrypted and not read yet: `plain[plain_at..]`.
    plain: Vec<u8>,
    plain_at: usize,
    eof: bool,
    /// What a read or a write must be done by.
    deadline: Instant,
    /// The credential `ctx` was made with: kept alive by this reference.
    identity: Arc<Identity>,
}

impl TlsStream {
    /// Sets what the reads and writes that follow must be done by.
    pub fn set_deadline(&mut self, deadline: Instant) -> io::Result<()> {
        self.deadline = deadline;
        arm(&self.stream, deadline)
    }

    /// Sends the close alert, so the peer sees the end of the data and not a
    /// cut connection. Best effort.
    fn close_notify(&mut self) {
        let mut code = SCHANNEL_SHUTDOWN;
        let mut token = [SecBuffer {
            cbBuffer: size_of::<u32>() as u32,
            BufferType: SECBUFFER_TOKEN,
            pvBuffer: (&raw mut code).cast(),
        }];
        let desc = SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 1, pBuffers: token.as_mut_ptr() };
        // SAFETY: `ctx` is established; the description points at locals.
        if unsafe { ApplyControlToken(&self.ctx.handle, &desc) }.is_err() {
            return;
        }
        let mut output = [SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_TOKEN, pvBuffer: std::ptr::null_mut() }];
        let mut output_desc =
            SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 1, pBuffers: output.as_mut_ptr() };
        let mut attrs = 0u32;
        let ctx: *mut SecHandle = &raw mut self.ctx.handle;
        // SAFETY: as in `Identity::accept`; the context is the one made there
        // and `identity` keeps the credential alive.
        let _ = unsafe {
            AcceptSecurityContext(
                Some(&self.identity.cred),
                Some(ctx.cast_const()),
                None,
                ASC_REQ_ALLOCATE_MEMORY | ASC_REQ_CONFIDENTIALITY | ASC_REQ_STREAM,
                0,
                Some(ctx),
                Some(&mut output_desc),
                &mut attrs,
                None,
            )
        };
        let alert = output[0];
        if alert.cbBuffer > 0 && !alert.pvBuffer.is_null() {
            // SAFETY: `cbBuffer` bytes at `pvBuffer` are SChannel's output.
            let bytes = unsafe { std::slice::from_raw_parts(alert.pvBuffer.cast::<u8>(), alert.cbBuffer as usize) };
            let _ = arm(&self.stream, Instant::now() + CLOSE_WAIT).and_then(|()| self.stream.write_all(bytes));
            // SAFETY: allocated by SChannel for the call above, freed once.
            let _ = unsafe { FreeContextBuffer(alert.pvBuffer) };
        }
    }
}

impl Drop for TlsStream {
    fn drop(&mut self) {
        // (`ctx` deletes the context after this.)
        self.close_notify();
    }
}

impl Read for TlsStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let mut need_more = self.raw.is_empty();
        loop {
            if self.plain_at < self.plain.len() {
                let n = out.len().min(self.plain.len() - self.plain_at);
                out[..n].copy_from_slice(&self.plain[self.plain_at..self.plain_at + n]);
                self.plain_at += n;
                return Ok(n);
            }
            if self.eof {
                return Ok(0);
            }
            if need_more {
                let mut chunk = [0u8; 8192];
                arm(&self.stream, self.deadline)?;
                let n = self.stream.read(&mut chunk)?;
                if n == 0 {
                    self.eof = true;
                    return Ok(0);
                }
                self.raw.extend_from_slice(&chunk[..n]);
                if self.raw.len() > HANDSHAKE_MAX * 4 {
                    return Err(io::Error::other("record too long"));
                }
            }
            let mut buffers = [
                SecBuffer {
                    cbBuffer: self.raw.len() as u32,
                    BufferType: SECBUFFER_DATA,
                    pvBuffer: self.raw.as_mut_ptr().cast(),
                },
                SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_EMPTY, pvBuffer: std::ptr::null_mut() },
                SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_EMPTY, pvBuffer: std::ptr::null_mut() },
                SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_EMPTY, pvBuffer: std::ptr::null_mut() },
            ];
            let desc = SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 4, pBuffers: buffers.as_mut_ptr() };
            // SAFETY: `ctx` is established; `raw` outlives the call and
            // SChannel decrypts inside it, leaving the buffer descriptions
            // pointing into it.
            let status = unsafe { DecryptMessage(&self.ctx.handle, &desc, 0, None) };
            if status == SEC_E_INCOMPLETE_MESSAGE {
                need_more = true;
                continue;
            }
            if status == SEC_I_CONTEXT_EXPIRED {
                self.eof = true;
                return Ok(0);
            }
            if status != SEC_E_OK {
                return Err(io::Error::other(format!("DecryptMessage: {status:?}")));
            }
            self.plain.clear();
            self.plain_at = 0;
            let mut extra = 0usize;
            for b in &buffers {
                if b.BufferType == SECBUFFER_DATA && !b.pvBuffer.is_null() {
                    // SAFETY: SChannel says `cbBuffer` plaintext bytes at
                    // `pvBuffer`, inside `raw`, which is not touched until
                    // they are copied.
                    let data = unsafe { std::slice::from_raw_parts(b.pvBuffer.cast::<u8>(), b.cbBuffer as usize) };
                    self.plain.extend_from_slice(data);
                } else if b.BufferType == SECBUFFER_EXTRA {
                    extra = b.cbBuffer as usize;
                }
            }
            let keep_from = self.raw.len() - extra.min(self.raw.len());
            self.raw.drain(..keep_from);
            need_more = self.raw.is_empty();
        }
    }
}

impl Write for TlsStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.is_empty() {
            return Ok(0);
        }
        let n = data.len().min(self.sizes.cbMaximumMessage as usize);
        let header = self.sizes.cbHeader as usize;
        let trailer = self.sizes.cbTrailer as usize;
        let mut record = vec![0u8; header + n + trailer];
        record[header..header + n].copy_from_slice(&data[..n]);
        let base = record.as_mut_ptr();
        // SAFETY: the three parts lie inside `record`, which is
        // `header + n + trailer` long.
        let mut buffers = unsafe {
            [
                SecBuffer { cbBuffer: header as u32, BufferType: SECBUFFER_STREAM_HEADER, pvBuffer: base.cast() },
                SecBuffer { cbBuffer: n as u32, BufferType: SECBUFFER_DATA, pvBuffer: base.add(header).cast() },
                SecBuffer {
                    cbBuffer: trailer as u32,
                    BufferType: SECBUFFER_STREAM_TRAILER,
                    pvBuffer: base.add(header + n).cast(),
                },
                SecBuffer { cbBuffer: 0, BufferType: SECBUFFER_EMPTY, pvBuffer: std::ptr::null_mut() },
            ]
        };
        let desc = SecBufferDesc { ulVersion: SECBUFFER_VERSION, cBuffers: 4, pBuffers: buffers.as_mut_ptr() };
        // SAFETY: `ctx` is established; the buffers describe `record`, which
        // is encrypted in place.
        let status = unsafe { EncryptMessage(&self.ctx.handle, 0, &desc, 0) };
        if status != SEC_E_OK {
            return Err(io::Error::other(format!("EncryptMessage: {status:?}")));
        }
        let total = (buffers[0].cbBuffer + buffers[1].cbBuffer + buffers[2].cbBuffer) as usize;
        arm(&self.stream, self.deadline)?;
        self.stream.write_all(&record[..total.min(record.len())])?;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names_carry_their_process() {
        assert_eq!(key_owner("TaserSelftest-1234-taser-selftest"), Some(1234));
        assert_eq!(key_owner("TaserSelftest-1234-taser-selftest-untrusted"), Some(1234));
        assert_eq!(key_owner("TaserSelftest-taser-selftest"), None);
        assert_eq!(key_owner("TaserSelftest-1234"), None);
        assert_eq!(key_owner("Other-1234-x"), None);
        assert_eq!(key_owner(&key_name("x")), Some(std::process::id()));
        assert!(process_alive(std::process::id()));
    }

    /// Frees a key handle without deleting the key.
    fn close(key: NCRYPT_KEY_HANDLE) {
        // SAFETY: a handle `create_key` or `open_key` returned, freed once.
        let _ = unsafe { NCryptFreeObject(NCRYPT_HANDLE(key.0)) };
    }

    #[test]
    fn keys_of_ended_processes_are_removed_and_live_ones_stay() {
        let mut child = std::process::Command::new("cmd.exe").args(["/c", "exit"]).spawn().expect("cmd.exe runs");
        let dead = child.id();
        child.wait().expect("cmd.exe ends");
        assert!(!process_alive(dead), "process {dead} has ended");

        let provider = Provider::open().expect("the provider opens");
        let stale = wide(&format!("{KEY_PREFIX}{dead}-test"));
        let live = wide(&format!("{KEY_PREFIX}{}-test-live", std::process::id()));
        close(create_key(&provider, &stale).expect("a stale key"));
        close(create_key(&provider, &live).expect("a live key"));

        remove_stale_keys();

        let kept = open_key(&provider, &live);
        let gone = open_key(&provider, &stale);
        if let Some(key) = kept {
            // SAFETY: just opened; deleting frees the handle.
            let _ = unsafe { NCryptDeleteKey(key, 0) };
        }
        if let Some(key) = gone {
            // SAFETY: as above.
            let _ = unsafe { NCryptDeleteKey(key, 0) };
        }
        assert!(kept.is_some(), "a key of a running process stays");
        assert!(gone.is_none(), "a key of an ended process is removed");
    }
}
