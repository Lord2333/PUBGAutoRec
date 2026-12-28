//! Official PUBGAutoRec alpha0.2 plugin: 115 Netdisk QR + `ec115` rapid + Aliyun OSS multipart uploader.

mod client;
mod ec115;
mod oss;

use pubgautorec_plugin_sdk::{
    emit_event, load_plugin_env, read_initial_request, spawn_cancel_listener, PluginEvent,
};

use crate::client::{Pan115Client, Pan115Endpoints};

#[tokio::main]
async fn main() {
    let env = match load_plugin_env() {
        Ok(env) => env,
        Err(msg) => {
            emit_event(&PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: msg,
            });
            return;
        }
    };

    let request = match read_initial_request() {
        Ok(req) => req,
        Err(msg) => {
            emit_event(&PluginEvent::Error {
                code: "invalid_input".to_string(),
                message: msg,
            });
            return;
        }
    };

    let cancel = spawn_cancel_listener();
    let client = match Pan115Client::new(Pan115Endpoints::default()) {
        Ok(c) => c,
        Err(e) => {
            emit_event(&e.to_plugin_event());
            return;
        }
    };

    client
        .execute_request(&env, request, &cancel, |evt| emit_event(&evt))
        .await;
}
