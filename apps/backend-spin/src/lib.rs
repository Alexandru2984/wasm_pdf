//! Spin HTTP adapter for the portable backend contracts.

#[cfg(target_os = "wasi")]
mod runtime;

#[cfg(target_os = "wasi")]
#[allow(unsafe_code, clippy::same_length_and_capacity)] // SDK-generated canonical ABI export.
mod entrypoint {
    use spin_sdk::{
        http::{IncomingRequest, Response},
        http_component,
    };

    #[http_component]
    async fn handle(request: IncomingRequest) -> Response {
        super::runtime::handle(request).await
    }
}
