//! Background chunk meshing pool. Chunks are immutable snapshots (`Arc<Chunk>`),
//! so workers never block the network/game thread while baking geometry.

use crate::world::assets::Assets;
use crate::world::chunk::Chunk;
use crate::world::mesh::{mesh_chunk, ChunkMesh, ChunkView};
use crate::world::registry::Registry;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub type ChunkPos = (i32, i32);

pub struct MeshJob {
    pub pos: ChunkPos,
    pub version: u64,
    pub center: Arc<Chunk>,
    pub neighbors: [Option<Arc<Chunk>>; 8],
}

pub struct MeshResult {
    pub pos: ChunkPos,
    pub version: u64,
    pub mesh: Arc<ChunkMesh>,
    pub elapsed_ms: f32,
}

pub struct MeshPool {
    pub tx: Sender<MeshJob>,
    pub rx: Receiver<MeshResult>,
    pub threads: usize,
}

impl MeshPool {
    pub fn new(assets: Arc<Assets>, registry: Arc<Registry>, threads: usize) -> Self {
        let (tx, job_rx) = mpsc::channel::<MeshJob>();
        let (res_tx, rx) = mpsc::channel::<MeshResult>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let threads = threads.max(1);
        for i in 0..threads {
            let job_rx = job_rx.clone();
            let res_tx = res_tx.clone();
            let assets = assets.clone();
            let registry = registry.clone();
            let _ = std::thread::Builder::new()
                .name(format!("rustcraft-mesh-{i}"))
                .spawn(move || loop {
                    let job = {
                        let guard = job_rx.lock().unwrap();
                        match guard.recv() {
                            Ok(j) => j,
                            Err(_) => break,
                        }
                    };
                    let start = Instant::now();
                    let nb_refs: [Option<&Chunk>; 8] =
                        std::array::from_fn(|i| job.neighbors[i].as_deref());
                    let view = ChunkView {
                        center: &job.center,
                        neighbors: &nb_refs,
                    };
                    let mesh = mesh_chunk(&view, &assets, &registry);
                    let result = MeshResult {
                        pos: job.pos,
                        version: job.version,
                        mesh: Arc::new(mesh),
                        elapsed_ms: start.elapsed().as_secs_f32() * 1000.0,
                    };
                    if res_tx.send(result).is_err() {
                        break;
                    }
                });
        }
        Self { tx, rx, threads }
    }
}
