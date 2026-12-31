//! A file on a share, read as if it were on disk: in blocks, those that
//! follow fetched ahead once it is read in order.

use crate::{lock, Address, Connected, Failure, Shares};
use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::task::JoinHandle;

const BLOCK: u64 = 256 << 10;
/// How many blocks are fetched ahead at most: enough for the largest videos
/// over Wi-Fi.
const AHEAD: u64 = 16;
/// How many are kept.
const KEEP: usize = 32;

type Data = Arc<Vec<u8>>;

/// The open file, and the connection it is on.
struct Opened {
    reader: smb2::FileReader,
    on: Arc<Connected>,
}

enum Block {
    Here(Data),
    /// On its way.
    Coming(JoinHandle<smb2::Result<Vec<u8>>>),
}

struct State {
    opened: Arc<Opened>,
    /// Each with when it was last used.
    blocks: BTreeMap<u64, (u64, Block)>,
    clock: u64,
    /// The block read last, and how many follow it ahead.
    last: u64,
    ahead: u64,
}

pub struct File {
    shares: Shares,
    address: Address,
    len: u64,
    pos: u64,
    state: Mutex<State>,
}

impl File {
    pub(crate) fn open(shares: Shares, address: Address) -> io::Result<File> {
        let opened = shares.block(open(&shares, &address))?;
        Ok(File {
            len: opened.reader.size(),
            shares,
            address,
            pos: 0,
            state: Mutex::new(State {
                opened: Arc::new(opened),
                blocks: BTreeMap::new(),
                clock: 0,
                last: u64::MAX,
                ahead: 0,
            }),
        })
    }

    pub fn len(&self) -> u64 {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Reads from `at` on; fewer than asked for at the end of a block, none
    /// at the end of the file.
    pub fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        if at >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let i = at / BLOCK;
        let data = self.block(i)?;
        let from = (at - i * BLOCK) as usize;
        let rest = data.get(from..).unwrap_or_default();
        if rest.is_empty() {
            let text = format!("{} became shorter while it was read", self.address);
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, text));
        }
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        Ok(n)
    }

    fn block(&self, i: u64) -> io::Result<Data> {
        let s = &mut *lock(&self.state);
        s.clock += 1;
        if i != s.last {
            // In order: twice as far ahead each time. Elsewhere: only this.
            s.ahead = match i == s.last.wrapping_add(1) {
                true => (s.ahead * 2).clamp(1, AHEAD),
                false => 0,
            };
            s.last = i;
        }
        let end = self.len.div_ceil(BLOCK);
        for j in i..(i + 1 + s.ahead).min(end) {
            let now = s.clock;
            s.blocks
                .entry(j)
                .or_insert_with(|| {
                    let o = s.opened.clone();
                    let get = async move { o.reader.read_at(j * BLOCK, BLOCK).await };
                    (now, Block::Coming(self.shares.spawn(get)))
                })
                .0 = now;
        }
        while s.blocks.len() > KEEP {
            let oldest = s.blocks.iter().min_by_key(|b| b.1 .0).map(|b| *b.0);
            s.blocks.remove(&oldest.expect("there are some"));
        }
        let data = match s.blocks.remove(&i).expect("it was put there").1 {
            Block::Here(d) => d,
            Block::Coming(h) => match self.shares.block(h).map_err(io::Error::other)? {
                Ok(d) => Arc::new(d),
                Err(e) => Arc::new(self.again(s, i, e)?),
            },
        };
        s.blocks.insert(i, (s.clock, Block::Here(data.clone())));
        Ok(data)
    }

    /// Reads a block that failed on a file opened anew, if the connection
    /// was the trouble.
    fn again(&self, s: &mut State, i: u64, e: smb2::Error) -> io::Result<Vec<u8>> {
        if !crate::lost(&e) {
            return Err(io::Error::other(format!("{}: {e}", self.address)));
        }
        log::info!("{} was lost while reading: {e}", self.address.server);
        // (What is on its way comes from the old one.)
        s.blocks.retain(|_, b| matches!(b.1, Block::Here(_)));
        self.shares.block(async {
            self.shares
                .drop_connection(&self.address, &s.opened.on)
                .await;
            let new = Arc::new(open(&self.shares, &self.address).await?);
            if new.reader.size() != self.len {
                let text = format!("{} changed while it was read", self.address);
                return Err(io::Error::other(text));
            }
            s.opened = new.clone();
            let data = new.reader.read_at(i * BLOCK, BLOCK).await;
            data.map_err(|e| crate::failure(&e, &self.address, true).into())
        })
    }
}

async fn open(shares: &Shares, a: &Address) -> Result<Opened, Failure> {
    let opened = shares
        .retrying(a, async |c| {
            let reader = c.reader(&a.path).await?;
            *lock(&c.used) = Instant::now();
            Ok(Opened {
                reader,
                on: c.clone(),
            })
        })
        .await?;
    Ok(opened)
}

impl Read for File {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.read_at(self.pos, buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for File {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = to.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}
