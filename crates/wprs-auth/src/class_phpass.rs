//! Port of `PasswordHash` (`wp-includes/class-phpass.php`, phpass 0.5.4 / WordPress).

use md5::{Digest, Md5};

/// Rust port of `PasswordHash` (`wp-includes/class-phpass.php`).
#[derive(Debug, Clone)]
pub struct PasswordHash {
    pub itoa64: &'static [u8],
    pub iteration_count_log2: u32,
    pub portable_hashes: bool,
    pub random_state: Vec<u8>,
}

impl PasswordHash {
    const ITOA64: &'static [u8] =
        b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    const BCRYPT_ITOA64: &'static [u8] =
        b"./ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

    /// `PasswordHash::__construct( $iteration_count_log2, $portable_hashes )`
    pub fn new(iteration_count_log2: u32, portable_hashes: bool) -> Self {
        let count = if !(4..=31).contains(&iteration_count_log2) {
            8
        } else {
            iteration_count_log2
        };
        let mut seed = [0u8; 16];
        let _ = getrandom::fill(&mut seed);
        Self {
            itoa64: Self::ITOA64,
            iteration_count_log2: count,
            portable_hashes,
            random_state: seed.to_vec(),
        }
    }

    /// PHP4 constructor `PasswordHash::PasswordHash( $iteration_count_log2, $portable_hashes )`
    #[allow(clippy::self_named_constructors)]
    pub fn password_hash(iteration_count_log2: u32, portable_hashes: bool) -> Self {
        Self::new(iteration_count_log2, portable_hashes)
    }

    /// `PasswordHash::get_random_bytes( $count )`
    pub fn get_random_bytes(&mut self, count: usize) -> Vec<u8> {
        let mut out = vec![0u8; count];
        if getrandom::fill(&mut out).is_ok() {
            return out;
        }
        out.clear();
        while out.len() < count {
            let mut h1 = Md5::new();
            h1.update(&self.random_state);
            let d1 = h1.finalize();
            self.random_state = d1.to_vec();
            let mut h2 = Md5::new();
            h2.update(&self.random_state);
            out.extend_from_slice(&h2.finalize());
        }
        out.truncate(count);
        out
    }

    /// `PasswordHash::encode64( $input, $count )`
    pub fn encode64(&self, input: &[u8], count: usize) -> String {
        let mut out = Vec::new();
        let mut i = 0usize;
        if count == 0 || input.is_empty() {
            return String::new();
        }
        loop {
            let mut value = u32::from(input[i]);
            i += 1;
            out.push(self.itoa64[(value & 0x3f) as usize]);
            if i < count {
                value |= u32::from(input[i]) << 8;
            }
            out.push(self.itoa64[((value >> 6) & 0x3f) as usize]);
            if i >= count {
                break;
            }
            i += 1;
            if i < count {
                value |= u32::from(input[i]) << 16;
            }
            out.push(self.itoa64[((value >> 12) & 0x3f) as usize]);
            if i >= count {
                break;
            }
            i += 1;
            out.push(self.itoa64[((value >> 18) & 0x3f) as usize]);
            if i >= count {
                break;
            }
        }
        String::from_utf8(out).unwrap_or_default()
    }

    /// `PasswordHash::gensalt_private( $input )`
    pub fn gensalt_private(&self, input: &[u8]) -> String {
        let mut out = String::from("$P$");
        let idx = (self.iteration_count_log2 + 5).min(30) as usize;
        out.push(self.itoa64[idx] as char);
        out.push_str(&self.encode64(input, 6));
        out
    }

    /// `PasswordHash::crypt_private( $password, $setting )`
    pub fn crypt_private(&self, password: &[u8], setting: &str) -> String {
        let fail = if setting.starts_with("*0") {
            "*1"
        } else {
            "*0"
        };
        if setting.len() < 12 {
            return fail.to_string();
        }
        let id = &setting[..3];
        if id != "$P$" && id != "$H$" {
            return fail.to_string();
        }
        let count_char = setting.as_bytes()[3];
        let Some(count_log2) = self.itoa64.iter().position(|&b| b == count_char) else {
            return fail.to_string();
        };
        if !(7..=30).contains(&count_log2) {
            return fail.to_string();
        }
        let count = 1usize << count_log2;
        let salt = &setting.as_bytes()[4..12];
        if salt.len() != 8 {
            return fail.to_string();
        }

        let mut hasher = Md5::new();
        hasher.update(salt);
        hasher.update(password);
        let mut hash = hasher.finalize();

        for _ in 0..count {
            let mut h = Md5::new();
            h.update(hash);
            h.update(password);
            hash = h.finalize();
        }

        let mut out = setting[..12].to_string();
        out.push_str(&self.encode64(&hash, 16));
        out
    }

    /// `PasswordHash::gensalt_blowfish( $input )`
    pub fn gensalt_blowfish(&self, input: &[u8]) -> String {
        let mut out = String::from("$2a$");
        out.push((b'0' + (self.iteration_count_log2 / 10) as u8) as char);
        out.push((b'0' + (self.iteration_count_log2 % 10) as u8) as char);
        out.push('$');

        let mut i = 0usize;
        loop {
            let mut c1 = input[i];
            i += 1;
            out.push(Self::BCRYPT_ITOA64[(c1 >> 2) as usize] as char);
            c1 = (c1 & 0x03) << 4;
            if i >= 16 {
                out.push(Self::BCRYPT_ITOA64[c1 as usize] as char);
                break;
            }

            let mut c2 = input[i];
            i += 1;
            c1 |= c2 >> 4;
            out.push(Self::BCRYPT_ITOA64[c1 as usize] as char);
            c1 = (c2 & 0x0f) << 2;

            c2 = input[i];
            i += 1;
            c1 |= c2 >> 6;
            out.push(Self::BCRYPT_ITOA64[c1 as usize] as char);
            out.push(Self::BCRYPT_ITOA64[(c2 & 0x3f) as usize] as char);
        }
        out
    }

    /// `PasswordHash::HashPassword( $password )`
    pub fn hash_password(&mut self, password: &[u8]) -> String {
        if password.len() > 4096 {
            return "*".to_string();
        }
        let random = self.get_random_bytes(6);
        let setting = self.gensalt_private(&random);
        let hash = self.crypt_private(password, &setting);
        if hash.len() == 34 {
            hash
        } else {
            "*".to_string()
        }
    }

    /// `PasswordHash::CheckPassword( $password, $stored_hash )`
    pub fn check_password(&self, password: &[u8], stored_hash: &str) -> bool {
        if password.len() > 4096 {
            return false;
        }
        let hash = self.crypt_private(password, stored_hash);
        if hash.starts_with('*') {
            return false;
        }
        crate::cookie::constant_time_eq(hash.as_bytes(), stored_hash.as_bytes())
    }
}
