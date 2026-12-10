use std::{marker::PhantomData, sync::Arc};

use tokio::net::{UnixListener, UnixStream};

use crate::daemon::TasksManagerHandle;

const MAX_FRAME_SIZE: usize = 1024 * 1024;
pub const RPC_UNIX_SOCKET_PATH: &str = "/var/run/taskmaster.d/taskmaster.sock";

pub type ClientHandle = service::ClientHandle<UnixStream>;
pub use rpc_genie::client::Error as ConnectClientError;
pub use service::ServerStub;
#[allow(unused)]
pub use service::ServerStubMock;

pub type ServerHandle = service::ServerHandle<UnixListener>;
pub use rpc_genie::server::Error as StartServerError;
#[allow(unused)]
pub use service::ClientStub;
#[allow(unused)]
pub use service::ClientStubMock;

pub async fn connect_client() -> Result<ClientHandle, ConnectClientError> {
    rpc_genie::unix_socket::connect_client(
        RPC_UNIX_SOCKET_PATH,
        MAX_FRAME_SIZE,
        Arc::new(service::Client {
            _stream: PhantomData,
        }),
    )
    .await
}

pub async fn start_server(
    listener: UnixListener,
    tasks_manager_handle: Arc<TasksManagerHandle>,
) -> Result<ServerHandle, StartServerError> {
    rpc_genie::server::start_server_with_listener(
        listener,
        MAX_FRAME_SIZE,
        Arc::new(service::Server {
            tasks_manager_handle,
            _stream: PhantomData,
        }),
    )
    .await
}

#[rpc_genie::service]
mod service {
    use crate::daemon::{
        ConfigFileLoadOutcome, ReloadType, ServerCommandError, TasksManagerHandle,
        TasksManagerStatus,
    };
    use std::sync::Arc;

    pub struct Server<Stream> {
        pub(super) tasks_manager_handle: Arc<TasksManagerHandle>,
    }

    type Result<T, Err = ServerCommandError> = core::result::Result<T, Err>;

    impl<Stream> Server<Stream> {
        #[remote_method]
        pub async fn status(&self) -> Result<TasksManagerStatus> {
            self.tasks_manager_handle.status().await
        }

        #[remote_method]
        pub async fn reload(&self, reload_type: ReloadType) -> Result<ConfigFileLoadOutcome> {
            self.tasks_manager_handle.reload(reload_type).await
        }

        #[remote_method]
        pub async fn start(&self, task_name: String) -> Result<()> {
            self.tasks_manager_handle.start(task_name).await
        }

        #[remote_method]
        pub async fn restart(&self, task_name: String) -> Result<()> {
            self.tasks_manager_handle.restart(task_name).await
        }

        #[remote_method]
        pub async fn stop(&self, task_name: String) -> Result<()> {
            self.tasks_manager_handle.stop(task_name).await
        }

        #[remote_method]
        pub async fn stop_all_processes(&self) -> Result<()> {
            self.tasks_manager_handle.stop_all_processes().await
        }

        #[remote_method]
        pub async fn restore_config_file(&self) -> Result<()> {
            self.tasks_manager_handle.restore_config_file().await
        }

        #[remote_method]
        pub async fn shutdown(&self) -> Result<()> {
            self.tasks_manager_handle.shutdown().await
        }
    }

    pub struct Client<Stream> {}
}
