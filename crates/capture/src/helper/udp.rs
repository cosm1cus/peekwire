//! One way to the outside for each UDP socket of a program. Calls and games ask
//! one server which port others see, and expect the same one with everybody.

use std::{
    collections::HashMap,
    io,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};

use tokio::{net::UdpSocket, sync::mpsc, task::AbortHandle, time::sleep};

/// Datagrams that wait for a slow program. More are dropped, as any network does.
const QUEUE: usize = 1024;
/// After an error.
const REST: Duration = Duration::from_millis(5);

type Answers = Arc<Mutex<HashMap<(IpAddr, u16), mpsc::Sender<Vec<u8>>>>>;

/// Those in use, by the address of the program's socket.
#[derive(Default)]
pub struct Sockets(Mutex<HashMap<SocketAddr, Weak<Outside>>>);

struct Outside {
    socket: Arc<UdpSocket>,
    /// Who waits for the answers of each server.
    answers: Answers,
    reader: AbortHandle,
}

/// What one socket of a program exchanges with one server.
pub struct Flow {
    outside: Arc<Outside>,
    server: SocketAddr,
    answers: mpsc::Receiver<Vec<u8>>,
}

impl Sockets {
    /// `source` is the address to send from, which also chooses the adapter.
    pub fn flow(&self, client: SocketAddr, source: IpAddr, server: SocketAddr) -> io::Result<Flow> {
        let mut sockets = lock(&self.0);
        let known = sockets.get(&client).and_then(Weak::upgrade);
        let outside = match known {
            Some(outside) => outside,
            None => {
                let outside = Arc::new(Outside::open(source)?);
                sockets.retain(|_, outside| outside.strong_count() > 0);
                sockets.insert(client, Arc::downgrade(&outside));
                outside
            }
        };
        drop(sockets);
        let (sender, answers) = mpsc::channel(QUEUE);
        lock(&outside.answers).insert(place(server), sender);
        Ok(Flow {
            outside,
            server,
            answers,
        })
    }
}

impl Outside {
    fn open(source: IpAddr) -> io::Result<Self> {
        let socket = std::net::UdpSocket::bind((source, 0))?;
        socket.set_nonblocking(true)?;
        let socket = Arc::new(UdpSocket::from_std(socket)?);
        let answers = Answers::default();
        let reader = tokio::spawn(read(socket.clone(), answers.clone()));
        Ok(Self {
            socket,
            answers,
            reader: reader.abort_handle(),
        })
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl Flow {
    pub async fn send(&self, datagram: &[u8]) -> io::Result<()> {
        let sent = self.outside.socket.send_to(datagram, self.server).await;
        sent.map(drop)
    }

    /// `None` if another flow took over.
    pub async fn receive(&mut self) -> Option<Vec<u8>> {
        self.answers.recv().await
    }
}

impl Drop for Flow {
    fn drop(&mut self) {
        self.answers.close();
        // Another flow to the same server may have begun already.
        lock(&self.outside.answers).retain(|_, sender| !sender.is_closed());
    }
}

async fn read(socket: Arc<UdpSocket>, answers: Answers) {
    let mut buffer = vec![0; 65536];
    loop {
        let Ok((length, server)) = socket.recv_from(&mut buffer).await else {
            // Windows tells here that an earlier datagram was refused. Without
            // the network, it fails each time.
            sleep(REST).await;
            continue;
        };
        // Like most routers, this only lets those in that were written to.
        if let Some(sender) = lock(&answers).get(&place(server)) {
            let _ = sender.try_send(buffer[..length].to_vec());
        }
    }
}

/// IPv6 addresses have more parts, which may differ in an answer.
fn place(server: SocketAddr) -> (IpAddr, u16) {
    (server.ip(), server.port())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
