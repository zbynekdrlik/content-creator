use std::path::Path;

/// `cc-fake <port> <folder for the logins>`
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let port: u16 = args.next().ok_or("which port?")?.parse()?;
    let folder = args.next().ok_or("which folder?")?;
    let folder = Path::new(&folder);
    cc_fake::connect(folder)?;
    cc_fake::connect_reading(folder)?;
    cc_fake::connect_comments(folder)?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    axum::serve(listener, cc_fake::Fake::default().router()).await?;
    Ok(())
}
