//! Background chunk meshing pool. Chunks are immutable snapshots (`Arc<Chunk>`),
//! so workers never block the network/game thread while baking geometry.
//!
//! On hybrid CPUs (Intel 12th gen and newer: P-cores + E-cores) the pool runs one worker per
//! efficiency core, pinned to that core and at below-normal priority, so the performance cores
//! stay free for the game/render thread. On homogeneous CPUs it keeps the classic worker count
//! and leaves thread placement to the OS scheduler.

use crate::world::assets::Assets;
use crate::world::chunk::Chunk;
use crate::world::mesh::{mesh_chunk, ChunkMesh, ChunkView};
use crate::world::registry::Registry;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub type ChunkPos = (i32, i32);

/// Upper bound on workers pinned to E-cores (matches the classic 8-thread ceiling).
const MAX_E_CORE_WORKERS: usize = 8;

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
    /// Workers pinned to hardware efficiency cores (0 on homogeneous / non-Windows hosts).
    pub e_core_workers: usize,
}

/// Decides how many mesh workers to spawn and which E-core (if any) each one is pinned to.
fn worker_plan(requested: usize) -> Vec<Option<usize>> {
    let e_cores = crate::hybrid::detect().efficiency_core_masks();
    if e_cores.is_empty() {
        vec![None; requested.max(1)]
    } else {
        e_cores
            .into_iter()
            .take(MAX_E_CORE_WORKERS)
            .map(Some)
            .collect()
    }
}

impl MeshPool {
    pub fn new(assets: Arc<Assets>, registry: Arc<Registry>, threads: usize) -> Self {
        let (tx, job_rx) = mpsc::channel::<MeshJob>();
        let (res_tx, rx) = mpsc::channel::<MeshResult>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let plan = worker_plan(threads);
        let threads = plan.len();
        let e_core_workers = plan.iter().filter(|a| a.is_some()).count();
        if e_core_workers > 0 {
            log::info!("hybrid CPU: {e_core_workers} mesh workers pinned to E-cores; P-cores stay free for the game/render thread");
        }
        for (i, affinity) in plan.into_iter().enumerate() {
            let job_rx = job_rx.clone();
            let res_tx = res_tx.clone();
            let assets = assets.clone();
            let registry = registry.clone();
            let _ = std::thread::Builder::new()
                .name(format!("rustcraft-mesh-{i}"))
                .spawn(move || {
                    if let Some(mask) = affinity {
                        crate::hybrid::pin_current_thread_to_efficiency_core(mask);
                    }
                    loop {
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
                    }
                });
        }
        Self { tx, rx, threads, e_core_workers }
    }
}
