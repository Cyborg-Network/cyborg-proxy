use serde::{Deserialize, Serialize};
use std::error::Error;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::protocol::Message;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::connect_async;
use futures_util::{SinkExt, StreamExt};

#[derive(Serialize, Deserialize)]
struct ProxyMessage {
    target_ip: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // Bind to a local TCP listener
    let listener = TcpListener::bind("127.0.0.1:3000").await?;
    println!("Listening on ws://127.0.0.1:3000");

    while let Ok((stream, _)) = listener.accept().await {
        tokio::spawn(handle_connection(stream));
    }

    Ok(())
}

async fn handle_connection(stream: tokio::net::TcpStream) {
    let ws_stream = match accept_async(stream).await {
        Ok(ws_stream) => ws_stream,
        Err(e) => {
            eprintln!("Error during WebSocket handshake: {}", e);
            return;
        }
    };

    let (mut outgoing, mut incoming) = ws_stream.split();

    while let Some(message) = incoming.next().await {
        match message {
            Ok(Message::Text(text)) => {
                println!("Received message from cyborg-connect: {}", text);
                let proxy_message: ProxyMessage = match serde_json::from_str(&text) {
                    Ok(msg) => msg,
                    Err(e) => {
                        eprintln!("Failed to parse message: {}", e);
                        continue;
                    }
                };

                // Connect to the target backend WebSocket
                let target_url = format!("ws://{}:8081", proxy_message.target_ip);
                let backend_ws = match connect_async(&target_url).await {
                    Ok((backend_ws, _)) => backend_ws,
                    Err(e) => {
                        eprintln!("Failed to connect to node: {}", e);
                        continue;
                    }
                };

                let (mut backend_outgoing, mut backend_incoming) = backend_ws.split();

                // Forward data to the backend
                let re = backend_outgoing.send(Message::Text(text)).await;

                if let Ok(()) = re {
                    println!("Message sent to node");
                } else {
                    eprintln!("Failed to send message to backend");
                    continue;
                }

                // Concurrently handle both the backend and frontend streams using tokio::select!
                loop {
                    tokio::select! {
                        // Handle incoming messages from the backend
                        backend_msg = backend_incoming.next() => {
                            match backend_msg {
                                Some(Ok(Message::Text(response_text))) => {
                                    println!("Received response from node: {}", response_text);
                                    if let Err(e) = outgoing.send(Message::Text(response_text)).await {
                                        eprintln!("Error sending message to cyborg-connect: {}", e);
                                        break;
                                    }
                                }
                                Some(Err(e)) => {
                                    eprintln!("Error receiving message from node: {}", e);
                                    break;
                                }
                                None => {
                                    println!("Backend connection closed.");
                                    break;
                                }
                                // Close frames end this proxied session cleanly.
                                Some(Ok(Message::Close(_))) => {
                                    println!("Backend sent close frame.");
                                    break;
                                }
                                // Ping/Pong/Binary frames must not tear down the session.
                                Some(Ok(_)) => {}
                            }
                        }

                        // Handle incoming messages from the frontend
                        frontend_msg = incoming.next() => {
                            match frontend_msg {
                                Some(Ok(Message::Text(new_text))) => {
                                    println!("Received new message from cyborg-connect: {}", new_text);
                                    // Send this new message to the backend
                                    if let Err(e) = backend_outgoing.send(Message::Text(new_text)).await {
                                        eprintln!("Error sending message to backend: {}", e);
                                        break;
                                    }
                                }
                                Some(Err(e)) => {
                                    eprintln!("Error receiving message from cyborg-connect: {}", e);
                                    break;
                                }
                                None => {
                                    println!("Frontend connection closed.");
                                    break;
                                }
                                // Close frames end this proxied session cleanly.
                                Some(Ok(Message::Close(_))) => {
                                    println!("Frontend sent close frame.");
                                    break;
                                }
                                // Ping/Pong/Binary frames must not tear down the session.
                                Some(Ok(_)) => {}
                            }
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("Error receiving message from cyborg-connect: {}", e);
                break;
            }
            _ => {}
        }
    }

    println!("Connection closed.");
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::time::timeout;

    /// A Ping frame from the frontend must not drop the proxied session:
    /// a later backend reply still has to reach the client.
    #[tokio::test]
    async fn ping_frame_does_not_drop_session() {
        // Mock backend on the port the proxy dials (ws://<target_ip>:8081).
        let backend = TcpListener::bind("127.0.0.1:8081").await.unwrap();
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy.local_addr().unwrap();

        tokio::spawn(async move {
            let (stream, _) = proxy.accept().await.unwrap();
            handle_connection(stream).await;
        });

        let backend_task = tokio::spawn(async move {
            let (stream, _) = backend.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            // First message is the forwarded request.
            let first = ws.next().await.unwrap().unwrap();
            assert!(matches!(first, Message::Text(_)));
            // Give the client time to send its Ping, then reply.
            tokio::time::sleep(Duration::from_millis(300)).await;
            ws.send(Message::Text("pong-reply".into())).await.unwrap();
            // Keep the connection open until the client is done.
            let _ = timeout(Duration::from_secs(2), ws.next()).await;
        });

        let (mut client, _) = connect_async(format!("ws://{}", proxy_addr)).await.unwrap();
        client
            .send(Message::Text(r#"{"target_ip":"127.0.0.1"}"#.into()))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        client.send(Message::Ping(vec![1, 2, 3])).await.unwrap();

        // Skip any Pong frames; the Text reply must still arrive.
        let reply = timeout(Duration::from_secs(3), async {
            while let Some(msg) = client.next().await {
                match msg {
                    Ok(Message::Text(t)) => return Some(t),
                    Ok(Message::Pong(_)) => continue,
                    _ => return None,
                }
            }
            None
        })
        .await
        .expect("timed out waiting for backend reply");

        assert_eq!(reply.as_deref(), Some("pong-reply"));
        backend_task.abort();
    }
}
