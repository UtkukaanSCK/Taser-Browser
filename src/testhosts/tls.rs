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

use std::ffi::c_void;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use windows::Win32::Foundation::{SEC_E_INCOMPLETE_MESSAGE, SEC_E_OK, SEC_I_CONTEXT_EXPIRED, SEC_I_CONTINUE_NEEDED};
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
    BCRYPT_ECDSA_P256_ALGORITHM, CALG_SHA_256, CERT_CREATE_SELFSIGN_FLAGS, CERT_X500_NAME_STR,
    CRYPT_ALGORITHM_IDENTIFIER, CRYPT_INTEGER_BLOB, CRYPT_KEY_FLAGS, CRYPT_KEY_PROV_INFO,
    CertCreateSelfSignCertificate, CertStrToNameW, CryptHashPublicKeyInfo, HCRYPTPROV_OR_NCRYPT_KEY_HANDLE,
    NCRYPT_FLAGS, NCRYPT_KEY_HANDLE, NCRYPT_OVERWRITE_KEY_FLAG, NCRYPT_PROV_HANDLE, NCryptCreatePersistedKey,
    NCryptDeleteKey, NCryptFinalizeKey, NCryptOpenStorageProvider, X509_ASN_ENCODING, szOID_ECDSA_SHA256,
};
use windows::core::PCWSTR;

/// The provider that holds the keys: the software one, in the user's store.
const KSP: &str = "Microsoft Software Key Storage Provider";

/// The most a handshake may take in before it is given up (a real
/// ClientHello is a few hundred bytes).
const HANDSHAKE_MAX: usize = 64 * 1024;

fn win(what: &str, e: windows::core::Error) -> io::Error {
    io::Error::other(format!("{what}: {e}"))
}

/// A server certificate with its key, and the SChannel credential made
/// from them. They live until `delete_key` or the end of the process.
pub struct Identity {
    cred: SecHandle,
    key: NCRYPT_KEY_HANDLE,
    /// SHA-256 of the certificate's SubjectPublicKeyInfo, the form Chromium's
    /// `--ignore-certificate-errors-spki-list` takes (base64 of these bytes).
    pub spki_sha256: [u8; 32],
}

impl Identity {
    /// A new P-256 key and a certificate for `common_name`, signed by itself.
    ///
    /// The key has a name (`TaserSelftest-<common_name>`), so it is saved in
    /// the user's key store: SChannel does not find an unnamed, in-memory key
    /// (`No credentials are available`). A name from an earlier run that was
    /// killed is overwritten; `delete_key` removes it at the end of a run.
    pub fn new(common_name: &str) -> io::Result<Self> {
        let subject_name: Vec<u16> = format!("CN={common_name}").encode_utf16().chain(Some(0)).collect();
        let mut key_name: Vec<u16> = format!("TaserSelftest-{common_name}").encode_utf16().chain(Some(0)).collect();
        let mut provider_name: Vec<u16> = KSP.encode_utf16().chain(Some(0)).collect();
        // SAFETY: every call below gets pointers to locals or to buffers
        // that outlive it. The key handle and the certificate are kept for
        // the life of the process on purpose: SChannel reads the key
        // through the certificate whenever a handshake runs.
        unsafe {
            let mut provider = NCRYPT_PROV_HANDLE::default();
            NCryptOpenStorageProvider(&mut provider, PCWSTR(provider_name.as_ptr()), 0)
                .map_err(|e| win("NCryptOpenStorageProvider", e))?;
            let mut key = NCRYPT_KEY_HANDLE::default();
            NCryptCreatePersistedKey(
                provider,
                &mut key,
                BCRYPT_ECDSA_P256_ALGORITHM,
                PCWSTR(key_name.as_ptr()),
                Default::default(),
                NCRYPT_OVERWRITE_KEY_FLAG,
            )
            .map_err(|e| win("NCryptCreatePersistedKey", e))?;
            NCryptFinalizeKey(key, NCRYPT_FLAGS(0)).map_err(|e| win("NCryptFinalizeKey", e))?;

            match Self::certificate(key, &subject_name, &mut key_name, &mut provider_name) {
                Ok((cred, spki_sha256)) => Ok(Self { cred, key, spki_sha256 }),
                Err(e) => {
                    // Not left in the key store (this frees the handle too).
                    let _ = NCryptDeleteKey(key, 0);
                    Err(e)
                }
            }
        }
    }

    /// The certificate for `key`, which is named `key_name` in the provider
    /// `provider_name`, and the credential that serves it, with the hash of
    /// its public key.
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
        // outlive each call; the certificate lives as long as the process.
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

    /// Removes the key from the user's key store, and with it this identity:
    /// the handshakes after it fail.
    pub fn delete_key(&self) {
        // SAFETY: the credential and the key were made in `new` and are
        // released once; a handshake in flight may fail, which is the point.
        unsafe {
            let _ = FreeCredentialsHandle(&self.cred);
            let _ = NCryptDeleteKey(self.key, 0);
        }
    }

    /// Runs the server side of the handshake on `stream`. Fails if the
    /// client gives up (a browser that does not trust the certificate does).
    pub fn accept(&self, mut stream: TcpStream) -> io::Result<TlsStream> {
        let mut ctx = Context { handle: SecHandle::default(), made: false };
        let mut raw: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 8192];
        let mut need_more = true;
        loop {
            if need_more {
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
            // SAFETY: the credential is valid for the process; both buffer
            // descriptions point at locals that outlive the call; `ctx` is
            // only passed as the existing context once an earlier call
            // created it (`made`). With ASC_REQ_ALLOCATE_MEMORY the
            // output token is SChannel's: it is freed below.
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
            // A token to send, whatever the status (an alert too).
            let token = output[0];
            let sent = if token.cbBuffer > 0 && !token.pvBuffer.is_null() {
                // SAFETY: SChannel says `cbBuffer` bytes at `pvBuffer` are valid.
                let bytes = unsafe { std::slice::from_raw_parts(token.pvBuffer.cast::<u8>(), token.cbBuffer as usize) };
                let sent = stream.write_all(bytes);
                // SAFETY: allocated by SChannel for this call, freed once.
                let _ = unsafe { FreeContextBuffer(token.pvBuffer) };
                sent
            } else {
                Ok(())
            };
            if status == SEC_E_OK || status == SEC_I_CONTINUE_NEEDED {
                ctx.made = true;
            }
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
                    cred: self.cred,
                    ctx,
                    sizes,
                    raw,
                    plain: Vec::new(),
                    plain_at: 0,
                    eof: false,
                });
            }
            need_more = raw.is_empty();
        }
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
    cred: SecHandle,
    ctx: Context,
    sizes: SecPkgContext_StreamSizes,
    /// Received and not decrypted yet.
    raw: Vec<u8>,
    /// Decrypted and not read yet: `plain[plain_at..]`.
    plain: Vec<u8>,
    plain_at: usize,
    eof: bool,
}

impl TlsStream {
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
        // SAFETY: as in `Identity::accept`; the context is the one made there.
        let _ = unsafe {
            AcceptSecurityContext(
                Some(&self.cred),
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
            let _ = self.stream.write_all(bytes);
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
        self.stream.write_all(&record[..total.min(record.len())])?;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
