//! Check object members on the wire, before rmcp turns arguments into a map.
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, ready};

use rmcp::model::{ClientRequest, JsonRpcMessage};
use rmcp::service::{RxJsonRpcMessage, TxJsonRpcMessage};
use rmcp::transport::Transport;
use rmcp::transport::async_rw::{AsyncRwTransport, DEFAULT_MAX_LINE_LENGTH};
use rmcp::{ErrorData, RoleServer};
use tokio::io::{AsyncBufRead, AsyncRead, BufReader, ReadBuf, Stdin, Stdout};
use xcstrings_mcp::service::parser::parse_unique_json;

pub fn transport() -> impl Transport<RoleServer, Error = io::Error> {
    let (stdin, stdout) = rmcp::transport::io::stdio();
    let unique = Arc::new(AtomicBool::new(false));
    let reader = CheckedInput {
        input: BufReader::new(stdin),
        line: Vec::new(),
        unique: Arc::clone(&unique),
    };
    CheckedTransport {
        inner: AsyncRwTransport::new(reader, stdout),
        unique,
        pending: None,
    }
}

struct CheckedInput {
    input: BufReader<Stdin>,
    line: Vec<u8>,
    unique: Arc<AtomicBool>,
}

impl AsyncRead for CheckedInput {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let data = ready!(Pin::new(&mut this.input).poll_fill_buf(cx))?;
        let data = &data[..data.len().min(out.remaining())];
        // Never let rmcp read ahead into the next frame. Its receive() may
        // skip malformed lines, so update the verdict on every delimiter.
        let end = data.iter().position(|&b| b == b'\n');
        let chunk = &data[..end.map_or(data.len(), |i| i + 1)];
        let remaining = DEFAULT_MAX_LINE_LENGTH - this.line.len();
        this.line
            .extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        if end.is_some() {
            // rmcp drains oversized lines and handles their errors itself.
            let unique = chunk.len() <= remaining
                && std::str::from_utf8(&this.line)
                    .is_ok_and(|s| parse_unique_json(s.trim_start_matches('\u{feff}')).is_ok());
            this.unique.store(unique, Ordering::Relaxed);
            this.line.clear();
            this.line.shrink_to(64 * 1024);
        }
        out.put_slice(chunk);
        let consumed = chunk.len();
        Pin::new(&mut this.input).consume(consumed);
        Poll::Ready(Ok(()))
    }
}

type PendingReply = Pin<Box<dyn Future<Output = io::Result<()>> + Send>>;

struct CheckedTransport {
    inner: AsyncRwTransport<RoleServer, CheckedInput, Stdout>,
    unique: Arc<AtomicBool>,
    pending: Option<PendingReply>,
}

impl Transport<RoleServer> for CheckedTransport {
    type Error = io::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleServer>,
    ) -> impl Future<Output = io::Result<()>> + Send + 'static {
        self.inner.send(item)
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleServer>> {
        loop {
            // rmcp can cancel receive() during a concurrent response. Keep
            // the rejection until its write through the SDK finishes.
            if let Some(reply) = &mut self.pending {
                reply.await.ok()?;
                self.pending = None;
            }
            match self.inner.receive().await? {
                JsonRpcMessage::Request(request)
                    if matches!(request.request, ClientRequest::CallToolRequest(_))
                        && !self.unique.load(Ordering::Relaxed) =>
                {
                    let error =
                        ErrorData::invalid_request("Duplicate JSON member in tool call", None);
                    let reply = JsonRpcMessage::error(error, Some(request.id));
                    self.pending = Some(Box::pin(self.inner.send(reply)));
                }
                message => return Some(message),
            }
        }
    }

    async fn close(&mut self) -> io::Result<()> {
        self.inner.close().await
    }
}
