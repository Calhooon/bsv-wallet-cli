//! The doors' request body (#122 item 3): read as the client (bsv-desktop) reads
//! it, its rejections answered as every other refusal, `{code, message}`
//! with the framework's words, never its plain text. The client's Express
//! app runs `express.json()` then `express.text({ type: '*/*' })` and every
//! call `JSON.parse`s the string (bsv-desktop `b791cb2`,
//! `electron/httpServer.ts:89-90` and `183-189`, `src/walletByteJson.ts:140`),
//! so a body is JSON under any content type, and a request with none is
//! parsed by nothing and runs the call with `{}`; this reader does the
//! same. A body that does not parse and a field missing or of the wrong
//! type are the caller's request refused: 400 `VALIDATION_ERROR`, the
//! status the MetaNet Client answers for a request its wallet cannot read
//! (`src/onWalletReady.ts`, every call's `catch`), where axum answered 400
//! and 422 in text. The SDK's `HTTPWalletJSON` reads a refusal's body as
//! JSON before its status (ts-stack `edf6e03`,
//! `packages/sdk/src/wallet/substrates/HTTPWalletJSON.ts:319-340`), so a
//! text body reached it as a parse failure. A body that cannot be read is
//! the transport's and keeps axum's answer (a body over the cap is
//! `lenient_json_body`'s 413 `TOO_LARGE` before this).
//!
//! Nothing is built of a body before it is bounded (#753): a parser reads a
//! caller's bytes only through [`Bounded`], which a body past the size its
//! door reads never reaches and one nested deeper than 64 levels is refused
//! by, as a body that is not JSON.

use axum::body::Bytes;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, Request};
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;

use crate::relay::{nested_deeper_than, NESTING_MAX, TOO_DEEP};
use crate::server::error::{AppError, Kind};

/// A body known to nest [`NESTING_MAX`] levels at most: the only way from a
/// caller's bytes to a parser.
#[derive(Clone, Copy)]
pub(crate) struct Bounded<'a>(&'a [u8]);

/// A body nested deeper than [`NESTING_MAX`] levels.
#[derive(Debug)]
pub(crate) struct TooDeep;

impl<'a> Bounded<'a> {
    /// `body`, its nesting counted by a scan that allocates nothing.
    pub(crate) fn of(body: &'a [u8]) -> Result<Self, TooDeep> {
        if nested_deeper_than(NESTING_MAX, body) {
            Err(TooDeep)
        } else {
            Ok(Self(body))
        }
    }

    /// The bytes, for the parser about to read them. The test build counts
    /// each call ([`parses`]).
    pub(crate) fn to_parse(self) -> &'a [u8] {
        #[cfg(test)]
        parses::count();
        self.0
    }
}

impl TooDeep {
    /// The refusal's words, a body that is not JSON's.
    pub(crate) const WORDS: &'static str = TOO_DEEP;
}

impl IntoResponse for TooDeep {
    fn into_response(self) -> Response {
        AppError::new(Kind::Validation, Self::WORDS).into_response()
    }
}

/// How many times a caller's body was handed to a parser on this thread: a
/// test's router runs on the test's own (`#[tokio::test]`'s one thread).
#[cfg(test)]
pub(crate) mod parses {
    use std::cell::Cell;

    thread_local!(static PARSES: Cell<usize> = const { Cell::new(0) });

    pub(super) fn count() {
        PARSES.with(|n| n.set(n.get() + 1));
    }

    /// The count since the last call, which starts it again.
    pub(crate) fn taken() -> usize {
        PARSES.with(|n| n.replace(0))
    }
}

/// A request body read as `T`, or a response body written from it.
pub struct Json<T>(pub T);

impl<T, S> FromRequest<S> for Json<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        // JSON whatever the content type, as the client's `JSON.parse`
        // reads the string; with none, nothing is parsed and the call is `{}`.
        let read = if req.headers().contains_key(CONTENT_TYPE) {
            let bytes = Bytes::from_request(req, state)
                .await
                .map_err(IntoResponse::into_response)?;
            let body = Bounded::of(&bytes).map_err(IntoResponse::into_response)?;
            axum::Json::<T>::from_bytes(body.to_parse())
        } else {
            axum::Json::<T>::from_bytes(b"{}")
        };
        read.map(|axum::Json(value)| Self(value)).map_err(refused)
    }
}

impl<T: serde::Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        axum::Json(self.0).into_response()
    }
}

/// The framework's rejection as the door answers it.
fn refused(rejection: JsonRejection) -> Response {
    match rejection {
        JsonRejection::JsonDataError(_) | JsonRejection::JsonSyntaxError(_) => {
            AppError::new(Kind::Validation, rejection.body_text()).into_response()
        }
        other => other.into_response(),
    }
}
