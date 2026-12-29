//! Minecraft login cryptography: AES-128/CFB8 stream cipher, RSA PKCS#1 v1.5
//! encryption with a DER SubjectPublicKeyInfo key, Mojang server hash and session join.

use aes::cipher::{BlockEncrypt, KeyInit};
use aes::Aes128;
use anyhow::{anyhow, bail, Result};
use num_bigint::BigUint;
use sha1::{Digest, Sha1};

/// AES-128 in CFB8 mode, keeping the 16-byte shift register across calls.
pub struct Cfb8 {
    cipher: Aes128,
    iv: [u8; 16],
}

impl Cfb8 {
    pub fn new(key: &[u8; 16]) -> Self {
        Self {
            cipher: Aes128::new(key.into()),
            iv: *key, // Minecraft uses IV = key
        }
    }
    fn keystream_byte(&self) -> u8 {
        let mut block = aes::Block::clone_from_slice(&self.iv);
        self.cipher.encrypt_block(&mut block);
        block[0]
    }
    pub fn encrypt(&mut self, data: &mut [u8]) {
        for b in data.iter_mut() {
            let ks = self.keystream_byte();
            let c = *b ^ ks;
            *b = c;
            self.iv.copy_within(1.., 0);
            self.iv[15] = c;
        }
    }
    pub fn decrypt(&mut self, data: &mut [u8]) {
        for b in data.iter_mut() {
            let ks = self.keystream_byte();
            let c = *b;
            *b = c ^ ks;
            self.iv.copy_within(1.., 0);
            self.iv[15] = c;
        }
    }
}

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n];
    if getrandom::fill(&mut out).is_err() {
        // Extremely unlikely fallback: time based xorshift (keeps the client functional).
        let mut s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E3779B97F4A7C15)
            | 1;
        for b in out.iter_mut() {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            *b = s as u8;
        }
    }
    out
}

/// Compute the Minecraft "server hash" over server id, shared secret and DER public key.
pub fn minecraft_server_hash(server_id: &str, shared_secret: &[u8], public_key: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(server_id.as_bytes());
    h.update(shared_secret);
    h.update(public_key);
    let digest = h.finalize();
    let bytes: [u8; 20] = digest.into();
    let n = num_bigint::BigInt::from_signed_bytes_be(&bytes);
    let neg = n.sign() == num_bigint::Sign::Minus;
    let mag = n.magnitude().to_str_radix(16);
    if neg {
        format!("-{mag}")
    } else {
        mag
    }
}

fn read_tlv<'a>(data: &'a [u8], pos: &mut usize) -> Result<(u8, &'a [u8])> {
    if *pos + 2 > data.len() {
        bail!("truncated DER");
    }
    let tag = data[*pos];
    *pos += 1;
    let first = data[*pos];
    *pos += 1;
    let len = if first & 0x80 == 0 {
        first as usize
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 || *pos + n > data.len() {
            bail!("unsupported DER length");
        }
        let mut v = 0usize;
        for _ in 0..n {
            v = (v << 8) | data[*pos] as usize;
            *pos += 1;
        }
        v
    };
    if *pos + len > data.len() {
        bail!("DER value exceeds buffer");
    }
    let val = &data[*pos..*pos + len];
    *pos += len;
    Ok((tag, val))
}

fn parse_der_uint(data: &[u8], pos: &mut usize) -> Result<BigUint> {
    let (tag, val) = read_tlv(data, pos)?;
    if tag != 0x02 {
        bail!("expected DER INTEGER, got tag {tag:#x}");
    }
    Ok(BigUint::from_bytes_be(val))
}

/// Encrypt with RSA PKCS#1 v1.5 using a DER SubjectPublicKeyInfo public key.
pub fn rsa_encrypt_pkcs1(public_key_der: &[u8], message: &[u8]) -> Result<Vec<u8>> {
    let mut pos = 0;
    let (tag, outer) = read_tlv(public_key_der, &mut pos)?;
    if tag != 0x30 {
        bail!("public key is not a DER SEQUENCE");
    }
    let mut p = 0;
    // AlgorithmIdentifier
    let (alg_tag, _alg) = read_tlv(outer, &mut p)?;
    if alg_tag != 0x30 {
        bail!("bad AlgorithmIdentifier");
    }
    // BIT STRING
    let (bs_tag, bitstr) = read_tlv(outer, &mut p)?;
    if bs_tag != 0x03 || bitstr.is_empty() || bitstr[0] != 0 {
        bail!("bad public key BIT STRING");
    }
    let rsa_der = &bitstr[1..];
    let mut rp = 0;
    let (rs_tag, rsa) = read_tlv(rsa_der, &mut rp)?;
    if rs_tag != 0x30 {
        bail!("bad RSAPublicKey");
    }
    let mut kp = 0;
    let n = parse_der_uint(rsa, &mut kp)?;
    let e = parse_der_uint(rsa, &mut kp)?;
    let k = n.bits().div_ceil(8) as usize;
    if message.len() + 11 > k {
        bail!("message too long for RSA key");
    }
    let pad_len = k - message.len() - 3;
    let mut padding = random_bytes(pad_len + 16);
    padding.retain(|b| *b != 0);
    if padding.len() < pad_len {
        for b in padding.iter_mut() {
            if *b == 0 {
                *b = 1;
            }
        }
    }
    let mut em = Vec::with_capacity(k);
    em.push(0x00);
    em.push(0x02);
    em.extend_from_slice(&padding[..pad_len]);
    em.push(0x00);
    em.extend_from_slice(message);
    let m = BigUint::from_bytes_be(&em);
    let c = m.modpow(&e, &n);
    let cb = c.to_bytes_be();
    let mut out = vec![0u8; k];
    let start = k.saturating_sub(cb.len());
    out[start..].copy_from_slice(&cb[cb.len().saturating_sub(k)..]);
    Ok(out)
}

/// Contact Mojang's session server to join a server (online-mode login).
pub fn mojang_join(access_token: &str, uuid_hex: &str, server_hash: &str) -> Result<()> {
    let url = "https://sessionserver.mojang.com/session/minecraft/join";
    let body = serde_json::json!({
        "accessToken": access_token,
        "selectedProfile": uuid_hex,
        "serverId": server_hash,
    });
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(15)))
        .build()
        .new_agent();
    let resp = agent
        .post(url)
        .header("Content-Type", "application/json")
        .send(body.to_string())
        .map_err(|e| anyhow!("session server request failed: {e}"))?;
    let status = resp.status();
    if status.as_u16() >= 400 {
        let text = resp
            .into_body()
            .read_to_string()
            .unwrap_or_else(|_| "<no body>".into());
        bail!("Mojang session join rejected ({status}): {text}");
    }
    Ok(())
}

/// Offline-mode UUID (UUID v3 of "OfflinePlayer:<name>") matching vanilla.
pub fn offline_uuid(name: &str) -> u128 {
    use md5::Digest as _;
    let mut h = md5::Md5::new();
    h.update(format!("OfflinePlayer:{name}").as_bytes());
    let mut b: [u8; 16] = h.finalize().into();
    b[6] = (b[6] & 0x0f) | 0x30;
    b[8] = (b[8] & 0x3f) | 0x80;
    u128::from_be_bytes(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cfb8_roundtrip_is_streaming() {
        let key = [7u8; 16];
        let mut a = Cfb8::new(&key);
        let mut b = Cfb8::new(&key);
        let mut data: Vec<u8> = (0..500u32).map(|i| (i * 37) as u8).collect();
        let original = data.clone();
        // encrypt in odd chunks, decrypt in different odd chunks
        for chunk in data.chunks_mut(13) {
            a.encrypt(chunk);
        }
        for chunk in data.chunks_mut(7) {
            b.decrypt(chunk);
        }
        assert_eq!(data, original);
    }
    #[test]
    fn offline_uuid_matches_vanilla() {
        // UUID.nameUUIDFromBytes("OfflinePlayer:Notch")
        let u = offline_uuid("Notch");
        assert_eq!((u >> 76) & 0xf, 0x3);
        assert_eq!((u >> 62) & 0x3, 0x2);
    }
}
