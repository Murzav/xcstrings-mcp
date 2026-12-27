//! One serial translation worker per canonical catalog. Connections carry one
//! request. A client may retry discovery, but never a dispatched operation.
mod endpoint;
mod launch;

use crate::{XcStringsError, jobs};
use endpoint::Endpoint;
use serde_json::Value;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::time::timeout;

const VERSION: &[u8] = concat!("xcstrings-jobs/2/", env!("CARGO_PKG_VERSION")).as_bytes();
const IDLE: Duration = Duration::from_secs(30);
const STARTUP: Duration = Duration::from_secs(10);
const TRANSFER: Duration = Duration::from_secs(10);
const WAIT: Duration = Duration::from_secs(120);
pub(crate) const MAX_REQUEST: usize = 64 << 20;
const MAX_RESPONSE: usize = 256 << 20;

type Reply = Result<Value, String>;

/// Send a single request to this catalog's worker, starting it on demand.
pub async fn call(request: jobs::Request) -> Result<Value, XcStringsError> {
    let endpoint = Endpoint::new(&request.catalog)?;
    let bytes = serde_json::to_vec(&request)?;
    if bytes.len() > MAX_REQUEST {
        return Err(XcStringsError::InvalidFormat(
            "translation request exceeds 64 MiB".into(),
        ));
    }
    let catalog = request.catalog;
    // Large apply batches no longer need both decoded rows and wire bytes.
    drop(request.action);
    exchange(&endpoint, &catalog, &bytes).await
}

async fn exchange(
    endpoint: &Endpoint,
    catalog: &Path,
    bytes: &[u8],
) -> Result<Value, XcStringsError> {
    let mut stream = timeout(WAIT, ready(endpoint, catalog))
        .await
        .map_err(|_| io::Error::other("translation worker queue timed out before dispatch"))??;
    let reply: Reply = timeout(WAIT, async {
        send(&mut stream, VERSION).await?;
        send(&mut stream, bytes).await?;
        let response = receive(&mut stream, MAX_RESPONSE).await?;
        serde_json::from_slice(&response).map_err(io::Error::from)
    })
    .await
    .map_err(io::Error::from)
    .and_then(|result| result)
    .map_err(|error| {
        io::Error::other(format!(
            "translation worker failed ({error}), outcome unknown. Check translation status before retrying"
        ))
    })?;
    Ok(reply.map_err(io::Error::other)?)
}

async fn ready(endpoint: &Endpoint, catalog: &Path) -> Result<UnixStream, XcStringsError> {
    // An idle owner can exit with a just-connected client still in its backlog.
    // Wait for a server-first greeting before sending any job data.
    for _ in 0..2 {
        let mut stream = timeout(STARTUP, endpoint.connect_or_launch(catalog))
            .await
            .map_err(|_| io::Error::other("translation worker startup timed out"))??;
        same_user(&stream)?;
        match check_version(&mut stream).await {
            Ok(()) => return Ok(stream),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset
                ) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(io::Error::other("translation worker closed before dispatch").into())
}

fn same_user(stream: &UnixStream) -> io::Result<()> {
    // SAFETY: geteuid has no arguments or preconditions.
    if stream.peer_cred()?.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "unexpected worker peer",
        ));
    }
    Ok(())
}

async fn send(stream: &mut UnixStream, bytes: &[u8]) -> io::Result<()> {
    stream
        .write_u32(u32::try_from(bytes.len()).map_err(io::Error::other)?)
        .await?;
    stream.write_all(bytes).await
}

async fn receive(stream: &mut UnixStream, limit: usize) -> io::Result<Vec<u8>> {
    let size = stream.read_u32().await? as usize;
    if size > limit {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "worker frame too large",
        ));
    }
    // Allocate as bytes arrive. A disconnected peer may only send a header.
    let mut bytes = Vec::new();
    if stream.take(size as u64).read_to_end(&mut bytes).await? != size {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    Ok(bytes)
}

async fn check_version(stream: &mut UnixStream) -> io::Result<()> {
    if receive(stream, 128).await? != VERSION {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "incompatible translation worker; wait for idle exit or use --no-shared-worker",
        ));
    }
    Ok(())
}

/// Entry point for the hidden worker subcommand.
pub async fn serve(catalog: PathBuf) -> Result<(), XcStringsError> {
    let endpoint = Endpoint::new(&catalog)?;
    let owner = timeout(STARTUP, endpoint.bind())
        .await
        .map_err(|_| io::Error::other("translation worker bind timed out"))??;
    serve_until_idle(owner, &catalog, IDLE).await
}

async fn serve_until_idle(
    owner: endpoint::Owner<'_>,
    catalog: &Path,
    idle: Duration,
) -> Result<(), XcStringsError> {
    while let Ok(accepted) = timeout(idle, owner.listener.accept()).await {
        let (mut stream, _) = accepted?;
        // Never allow a broken client to terminate the shared worker.
        if let Err(error) = process(&mut stream, catalog).await {
            tracing::debug!(%error, "translation client disconnected");
        }
    }
    Ok(())
}

async fn process(stream: &mut UnixStream, catalog: &Path) -> io::Result<()> {
    same_user(stream)?;
    let request = timeout(TRANSFER, async {
        send(stream, VERSION).await?;
        check_version(stream).await?;
        serde_json::from_slice::<jobs::Request>(&receive(stream, MAX_REQUEST).await?)
            .map_err(io::Error::from)
    })
    .await??;
    let reply: Reply = if request.catalog != catalog || !request.glossary.is_absolute() {
        Err("translation request must use the worker catalog and an absolute glossary path".into())
    } else {
        jobs::execute(request)
            .await
            .map_err(|error| error.to_string())
    };
    let bytes = serde_json::to_vec(&reply)?;
    if bytes.len() > MAX_RESPONSE {
        return Err(io::Error::other("translation response exceeds 256 MiB"));
    }
    timeout(TRANSFER, send(stream, &bytes)).await?
}

#[cfg(test)]
mod tests;
