"""Retain the existing file-only urllib HTTPS trust, never infer another CA."""
import os
import ssl
import stat

_MAX_CA=4*1024*1024  # existing pinned native configured-CA bound


def _protected_directory(meta,owner):
    sticky_root=meta.st_uid==0 and bool(meta.st_mode&stat.S_ISVTX)
    return (stat.S_ISDIR(meta.st_mode) and meta.st_uid in (0,owner)
            and (not meta.st_mode&0o022 or sticky_root))


def _file_identity(meta):
    return (meta.st_dev,meta.st_ino,meta.st_mode,meta.st_uid,meta.st_gid,meta.st_nlink,
            meta.st_size,meta.st_mtime_ns,meta.st_ctime_ns)


def _protected_ca_bytes(path):
    # Existing configured CA authority only. Traverse exact open ancestors,
    # no symlink, no non-regular file, no group/world-writable contents.
    if not os.path.isabs(path) or os.path.normpath(path)!=path or path.startswith("//"):
        raise ValueError("unprotected CA")
    components=path.split("/")[1:]
    if not components or not all(components):
        raise ValueError("unprotected CA")
    owner=os.geteuid()
    common=os.O_RDONLY|os.O_NOFOLLOW|os.O_CLOEXEC|os.O_NONBLOCK
    directory=common|os.O_DIRECTORY
    parent=os.open("/",directory)
    try:
        if not _protected_directory(os.fstat(parent),owner):
            raise ValueError("unprotected CA")
        for part in components[:-1]:
            child=os.open(part,directory,dir_fd=parent)
            try:
                if not _protected_directory(os.fstat(child),owner):
                    raise ValueError("unprotected CA")
            except BaseException:
                os.close(child)
                raise
            os.close(parent)
            parent=child
        fd=os.open(components[-1],common,dir_fd=parent)
        try:
            before=os.fstat(fd)
            if (not stat.S_ISREG(before.st_mode) or before.st_uid not in (0,owner)
                    or before.st_mode&0o7022 or before.st_nlink!=1
                    or not 0<before.st_size<=_MAX_CA):
                raise ValueError("unprotected CA")
            data=bytearray()
            while len(data)<=_MAX_CA:
                chunk=os.read(fd,min(65536,_MAX_CA+1-len(data)))
                if not chunk:
                    break
                data.extend(chunk)
            after=os.fstat(fd)
            if (len(data)!=before.st_size or len(data)>_MAX_CA
                    or _file_identity(before)!=_file_identity(after)):
                raise ValueError("changed CA")
            return bytes(data)
        finally:
            os.close(fd)
    finally:
        os.close(parent)


def _ca_der_set(content):
    # Every certificate the native roots-only parser would accept must already
    # be an effective OpenSSL CA, not an ignored leaf or auxiliary trust block.
    roots=set()
    block=None
    for raw in content.split(b"\n"):
        line=raw[:-1] if raw.endswith(b"\r") else raw
        if block is None:
            if not line.strip():
                continue
            if line!=b"-----BEGIN CERTIFICATE-----":
                raise ValueError("non-certificate CA section")
            block=[line]
        elif line==b"-----END CERTIFICATE-----":
            if len(block)<2:
                raise ValueError("empty CA certificate")
            block.append(line)
            roots.add(ssl.PEM_cert_to_DER_cert(b"\n".join(block).decode("ascii")))
            block=None
        elif line and all(byte in b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=" for byte in line):
            block.append(line)
        else:
            raise ValueError("invalid CA certificate")
    if block is not None or not roots:
        raise ValueError("invalid CA bundle")
    return roots


def _standard_context(context):
    return (context.verify_mode==ssl.CERT_REQUIRED and context.check_hostname
            and context.minimum_version==ssl.TLSVersion.TLSv1_2
            and context.maximum_version in (ssl.TLSVersion.MAXIMUM_SUPPORTED,ssl.TLSVersion.TLSv1_3)
            and getattr(context,"security_level",None)==2
            and not context.options&(getattr(ssl,"OP_NO_TLSv1_2",0)|getattr(ssl,"OP_NO_TLSv1_3",0))
            and not context.verify_flags&(getattr(ssl,"VERIFY_CRL_CHECK_LEAF",0)|getattr(ssl,"VERIFY_CRL_CHECK_CHAIN",0)))


def existing_https_ca():
    # urllib's normal HTTPSConnection uses this exact standard factory. An
    # injected SSL context or lazy hashed CA directory cannot be reconstructed
    # as a roots-only native context without changing trust.
    if (ssl._create_default_https_context is not ssl.create_default_context
            or ssl.create_default_context.__module__!="ssl"
            or ssl.create_default_context.__name__!="create_default_context"):
        raise ValueError("unproven HTTPS context")
    paths=ssl.get_default_verify_paths()
    configured=os.environ.get(paths.openssl_cafile_env)
    if not configured or paths.cafile!=configured or paths.capath is not None:
        raise ValueError("unproven file-only HTTPS CA")
    content=_protected_ca_bytes(configured)
    # Compare the real legacy context roots against the same protected bytes
    # interpreted standalone. Native strict certificate-only PEM parsing then
    # rejects unknown/trusted auxiliary sections rather than merging defaults.
    legacy=ssl._create_default_https_context()
    retained=ssl.create_default_context(cadata=content.decode("ascii"))
    roots=set(legacy.get_ca_certs(binary_form=True))
    if (not roots or roots!=set(retained.get_ca_certs(binary_form=True))
            or roots!=_ca_der_set(content) or _protected_ca_bytes(configured)!=content
            or not _standard_context(legacy) or not _standard_context(retained)
            or legacy.verify_flags!=retained.verify_flags
            or ssl._create_default_https_context is not ssl.create_default_context
            or ssl.get_default_verify_paths()!=paths or os.environ.get(paths.openssl_cafile_env)!=configured):
        raise ValueError("unproven HTTPS trust")
    return content
