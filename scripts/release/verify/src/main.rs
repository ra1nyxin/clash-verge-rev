use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use std::{env, error::Error, fs, path::Path};

fn decode(text: &str) -> Result<String, Box<dyn Error>> {
    Ok(String::from_utf8(STANDARD.decode(text.trim())?)?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let key = PublicKey::decode(&decode(&env::var("TAURI_SIGNING_PUBLIC_KEY")?)?)?;
    for file in env::args().skip(1) {
        let encoded = fs::read_to_string(format!("{file}.sig"))?;
        let signature = Signature::decode(&decode(&encoded)?)?;
        let bytes = fs::read(&file)?;
        key.verify(&bytes, &signature, false)?;
        let name = Path::new(&file)
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("Missing file name")?;
        if bytes.is_empty() || !signature.trusted_comment().ends_with(&format!("\tfile:{name}")) {
            return Err(format!("Empty package or signed name mismatch for {name}").into());
        }
        println!("{}", encoded.trim());
    }
    Ok(())
}
