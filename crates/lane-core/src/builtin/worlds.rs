//! Worlds and world backup actions.

use serde::Deserialize;
use serde_json::{json, Value};

use super::{args, idle, instance_by_id, valid_world, InstanceArg};
use crate::{
    actions::ActionRegistry, backups, instances::Instance, unix_now, Core, CoreError,
    Permission as P,
};

#[derive(Deserialize)]
struct WorldArg {
    instance: String,
    world: String,
}

/// Fast count of valid world folders in `saves/` (no recursive `dir_size` or `icon.png` reads).
pub(super) fn count_worlds(saves: &std::path::Path) -> usize {
    let Ok(rd) = std::fs::read_dir(saves) else {
        return 0;
    };
    rd.flatten()
        .filter(|e| {
            e.file_name()
                .into_string()
                .ok()
                .is_some_and(|n| valid_world(&n))
                && e.path().join("level.dat").is_file()
        })
        .count()
}

/// Metadata extracted from a Minecraft world's gzipped NBT `level.dat`.
#[derive(Debug, Default)]
struct LevelNbt {
    name: Option<String>,
    last_played_secs: Option<u64>,
    gamemode: Option<&'static str>,
    hardcore: bool,
    mc_version: Option<String>,
}

/// Minimal, safe, zero-dependency NBT parser for Minecraft `level.dat` (gzipped or raw).
/// Caps decompressed payload at 4 MiB and nesting depth at 32.
fn parse_level_dat(path: &std::path::Path) -> Option<LevelNbt> {
    use std::io::Read;
    const MAX_NBT: usize = 4 << 20;
    let raw = std::fs::read(path).ok()?;
    let bytes = if raw.starts_with(&[0x1f, 0x8b]) {
        let mut gz = flate2::read::GzDecoder::new(&raw[..]);
        let mut out = Vec::new();
        (&mut gz)
            .take((MAX_NBT + 1) as u64)
            .read_to_end(&mut out)
            .ok()?;
        if out.len() > MAX_NBT {
            return None;
        }
        out
    } else if raw.len() <= MAX_NBT {
        raw
    } else {
        return None;
    };

    struct Cursor<'a> {
        b: &'a [u8],
        pos: usize,
    }
    impl<'a> Cursor<'a> {
        fn u8(&mut self) -> Option<u8> {
            let v = *self.b.get(self.pos)?;
            self.pos += 1;
            Some(v)
        }
        fn i16(&mut self) -> Option<i16> {
            let s = self.b.get(self.pos..self.pos + 2)?;
            self.pos += 2;
            Some(i16::from_be_bytes([s[0], s[1]]))
        }
        fn u16(&mut self) -> Option<u16> {
            Some(self.i16()? as u16)
        }
        fn i32(&mut self) -> Option<i32> {
            let s = self.b.get(self.pos..self.pos + 4)?;
            self.pos += 4;
            Some(i32::from_be_bytes([s[0], s[1], s[2], s[3]]))
        }
        fn i64(&mut self) -> Option<i64> {
            let s = self.b.get(self.pos..self.pos + 8)?;
            self.pos += 8;
            Some(i64::from_be_bytes([
                s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
            ]))
        }
        fn skip(&mut self, n: usize) -> Option<()> {
            let end = self.pos.checked_add(n)?;
            if end > self.b.len() {
                return None;
            }
            self.pos = end;
            Some(())
        }
        fn string(&mut self) -> Option<String> {
            let len = self.u16()? as usize;
            let s = self.b.get(self.pos..self.pos + len)?;
            self.pos += len;
            Some(String::from_utf8_lossy(s).into_owned())
        }
        fn skip_payload(&mut self, tag: u8, depth: u8) -> Option<()> {
            if depth > 32 {
                return None;
            }
            match tag {
                0 => Some(()),
                1 => self.skip(1),
                2 => self.skip(2),
                3 | 5 => self.skip(4),
                4 | 6 => self.skip(8),
                7 => {
                    let n = usize::try_from(self.i32()?).ok()?;
                    self.skip(n)
                }
                8 => {
                    let n = self.u16()? as usize;
                    self.skip(n)
                }
                9 => {
                    let elem = self.u8()?;
                    let n = usize::try_from(self.i32()?).ok()?;
                    for _ in 0..n {
                        self.skip_payload(elem, depth + 1)?;
                    }
                    Some(())
                }
                10 => {
                    loop {
                        let t = self.u8()?;
                        if t == 0 {
                            break;
                        }
                        let _ = self.string()?;
                        self.skip_payload(t, depth + 1)?;
                    }
                    Some(())
                }
                11 => {
                    let n = usize::try_from(self.i32()?).ok()?;
                    self.skip(n.checked_mul(4)?)
                }
                12 => {
                    let n = usize::try_from(self.i32()?).ok()?;
                    self.skip(n.checked_mul(8)?)
                }
                _ => None,
            }
        }
    }

    let mut cur = Cursor { b: &bytes, pos: 0 };
    if cur.u8()? != 10 {
        return None;
    }
    let _root_name = cur.string()?;
    let mut info = LevelNbt::default();

    // Find top-level `Data` compound.
    loop {
        let tag = cur.u8()?;
        if tag == 0 {
            break;
        }
        let key = cur.string()?;
        if tag == 10 && key == "Data" {
            loop {
                let dt = cur.u8()?;
                if dt == 0 {
                    break;
                }
                let dk = cur.string()?;
                match (dt, dk.as_str()) {
                    (8, "LevelName") => {
                        let s = cur.string()?;
                        let clean: String =
                            s.chars().filter(|c| !c.is_control()).take(128).collect();
                        if !clean.trim().is_empty() {
                            info.name = Some(clean);
                        }
                    }
                    (4, "LastPlayed") => {
                        let ms = cur.i64()?;
                        if ms > 0 {
                            info.last_played_secs = Some((ms as u64) / 1000);
                        }
                    }
                    (3, "GameType") => {
                        info.gamemode = match cur.i32()? {
                            0 => Some("survival"),
                            1 => Some("creative"),
                            2 => Some("adventure"),
                            3 => Some("spectator"),
                            _ => None,
                        };
                    }
                    (1, "hardcore") => {
                        info.hardcore = cur.u8()? != 0;
                    }
                    (10, "Version") => loop {
                        let vt = cur.u8()?;
                        if vt == 0 {
                            break;
                        }
                        let vk = cur.string()?;
                        if vt == 8 && vk == "Name" {
                            let v = cur.string()?;
                            if !v.trim().is_empty() {
                                info.mc_version = Some(v);
                            }
                        } else {
                            cur.skip_payload(vt, 2)?;
                        }
                    },
                    _ => cur.skip_payload(dt, 1)?,
                }
            }
            break;
        } else {
            cur.skip_payload(tag, 1)?;
        }
    }
    Some(info)
}

/// Worlds in `saves/` (folders with a `level.dat`), last played first.
/// When `with_stats` is false, skips recursive `dir_size` and `icon.png` reads for fast pickers.
pub(super) fn list_worlds(saves: &std::path::Path, with_stats: bool) -> Vec<Value> {
    let Ok(rd) = std::fs::read_dir(saves) else {
        return Vec::new();
    };
    let mut out: Vec<(u64, String, LevelNbt)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e
                .file_name()
                .into_string()
                .ok()
                .filter(|n| valid_world(n))?;
            let level = e.path().join("level.dat");
            let m = std::fs::metadata(&level).ok()?;
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            let nbt = parse_level_dat(&level).unwrap_or_default();
            let last = nbt.last_played_secs.unwrap_or(mtime);
            Some((last, name, nbt))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let copies = if with_stats {
        saves.parent().map(backups::files).unwrap_or_default()
    } else {
        Vec::new()
    };
    out.into_iter()
        .map(|(t, folder, nbt)| {
            let d = saves.join(&folder);
            let display = nbt.name.unwrap_or_else(|| folder.clone());
            let icon = if with_stats {
                std::fs::metadata(d.join("icon.png"))
                    .ok()
                    .filter(|m| m.len() <= 256 * 1024)
                    .and_then(|_| std::fs::read(d.join("icon.png")).ok())
                    .filter(|b| b.starts_with(b"\x89PNG"))
                    .map(|b| format!("data:image/png;base64,{}", crate::skins::b64_encode(&b)))
            } else {
                None
            };
            let n = copies
                .iter()
                .filter(|f| backups::matches(f, &folder))
                .count();
            let size = if with_stats { dir_size(&d, 0) } else { 0 };
            json!({
                "id": folder,
                "name": display,
                "last_played": t,
                "icon": icon,
                "size": size,
                "backups": n,
                "gamemode": nbt.gamemode,
                "hardcore": nbt.hardcore,
                "mc_version": nbt.mc_version,
            })
        })
        .collect()
}

/// Bytes under `d` (a few levels deep is plenty for a world).
fn dir_size(d: &std::path::Path, depth: u8) -> u64 {
    let Ok(rd) = std::fs::read_dir(d) else {
        return 0;
    };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() && depth < 6 => dir_size(&e.path(), depth + 1),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

/// A world folder of an instance that really exists.
fn world_dir(
    c: &Core,
    instance: &str,
    world: &str,
) -> Result<(Instance, std::path::PathBuf), CoreError> {
    if !valid_world(world) {
        return Err(CoreError::BadArgs(format!("bad world: {world}")));
    }
    let i = instance_by_id(c, instance)?;
    let d = i.game_dir(&c.instances_root()).join("saves").join(world);
    if !d.join("level.dat").is_file() {
        return Err(CoreError::BadArgs(format!("no such world: {world}")));
    }
    Ok((i, d))
}

pub(super) fn register(r: &mut ActionRegistry) {
    r.register("worlds.folder", P::InstancesRead, true, |c, a| async move {
        let WorldArg { instance, world } = args(a)?;
        let (_, d) = world_dir(&c, &instance, &world)?;
        Ok(json!({ "instance": instance, "world": world, "path": d }))
    });
    r.register(
        "worlds.delete",
        P::InstancesManage,
        false,
        |c, a| async move {
            let WorldArg { instance, world } = args(a)?;
            let trash = {
                let _g = c.state_lock.lock().await;
                let (i, d) = world_dir(&c, &instance, &world)?;
                idle(&c, &i)?;
                let trash =
                    d.with_file_name(format!(".deleting-{}-{}", world, uuid::Uuid::new_v4()));
                std::fs::rename(&d, &trash).map_err(|e| {
                    CoreError::msg(format!(
                        "Не удалось удалить мир (папка открыта в другой программе?): {e}"
                    ))
                })?;
                trash
            };
            let cleaned = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&trash).is_ok())
                .await
                .unwrap_or(false);
            Ok(json!({ "instance": instance, "world": world, "deleted": true, "files_removed": cleaned }))
        },
    );
    // World backups: zip copies in `<game dir>/backups/`, named like the game's own "Make Backup".
    // Works even when `level.dat` is missing or corrupted so backups remain accessible for recovery.
    r.register(
        "worlds.backups",
        P::InstancesRead,
        false,
        |c, a| async move {
            let WorldArg { instance, world } = args(a)?;
            if !valid_world(&world) {
                return Err(CoreError::BadArgs(format!("bad world: {world}")));
            }
            let i = instance_by_id(&c, &instance)?;
            let g = i.game_dir(&c.instances_root());
            Ok(json!(backups::list(&g, &world)))
        },
    );
    r.register(
        "worlds.backup",
        P::InstancesManage,
        false,
        |c, a| async move {
            let WorldArg { instance, world } = args(a)?;
            let _rel = c.relocate_lock.read().await;
            let lock = c.instance_lock(&instance);
            let _op = lock.lock().await;
            let (i, _) = world_dir(&c, &instance, &world)?;
            idle(&c, &i)?;
            let g = i.game_dir(&c.instances_root());
            tokio::task::spawn_blocking(move || backups::create(&g, &world, unix_now()))
                .await
                .map_err(|e| CoreError::msg(e.to_string()))?
        },
    );
    r.register(
        "worlds.restore",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                world: String,
                backup: String,
            }
            let A {
                instance,
                world,
                backup,
            } = args(a)?;
            if !valid_world(&world) {
                return Err(CoreError::BadArgs(format!("bad world: {world}")));
            }
            let _rel = c.relocate_lock.read().await;
            let lock = c.instance_lock(&instance);
            let _op = lock.lock().await;
            let i = instance_by_id(&c, &instance)?;
            idle(&c, &i)?;
            let g = i.game_dir(&c.instances_root());
            let c2 = std::sync::Arc::clone(&c);
            let id = i.id.clone();
            tokio::task::spawn_blocking(move || {
                backups::restore(&g, &world, &backup, unix_now(), || {
                    c2.game_running.is_busy(&id)
                })
            })
            .await
            .map_err(|e| CoreError::msg(e.to_string()))?
        },
    );
    r.register(
        "worlds.backup_delete",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                world: String,
                backup: String,
            }
            let A {
                instance,
                world,
                backup,
            } = args(a)?;
            if !valid_world(&world) {
                return Err(CoreError::BadArgs(format!("bad world: {world}")));
            }
            let i = instance_by_id(&c, &instance)?;
            backups::delete(&i.game_dir(&c.instances_root()), &world, &backup)?;
            Ok(json!({ "deleted": true }))
        },
    );
    r.register(
        "worlds.backups_folder",
        P::InstancesRead,
        true,
        |c, a| async move {
            let InstanceArg { instance } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            let d = backups::dir(&i.game_dir(&c.instances_root()));
            std::fs::create_dir_all(&d)?;
            Ok(json!({ "instance": instance, "path": d }))
        },
    );
    r.register(
        "worlds.duplicate",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                world: String,
                #[serde(default)]
                name: Option<String>,
            }
            let A {
                instance,
                world,
                name,
            } = args(a)?;
            let _rel = c.relocate_lock.read().await;
            let lock = c.instance_lock(&instance);
            let _op = lock.lock().await;
            let (i, src) = world_dir(&c, &instance, &world)?;
            idle(&c, &i)?;
            let saves = src
                .parent()
                .ok_or_else(|| CoreError::msg("bad saves folder"))?
                .to_path_buf();
            let base = name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(crate::instances::folder_base)
                .unwrap_or_else(|| format!("{world} (copy)"));
            let dst_name = crate::instances::unique_folder(&base, |cand| saves.join(cand).exists());
            if !valid_world(&dst_name) {
                return Err(CoreError::BadArgs("Недопустимое имя мира".into()));
            }
            let dst = saves.join(&dst_name);
            tokio::task::spawn_blocking(move || -> Result<(), CoreError> {
                crate::fs_safe::copy_dir_no_symlinks(&src, &dst, 32)?;
                let _ = std::fs::remove_file(dst.join("session.lock"));
                Ok(())
            })
            .await
            .map_err(|e| CoreError::msg(e.to_string()))??;
            Ok(json!({ "instance": instance, "world": dst_name }))
        },
    );
    r.register(
        "worlds.rename",
        P::InstancesManage,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                world: String,
                name: String,
            }
            let A {
                instance,
                world,
                name,
            } = args(a)?;
            let new_folder = crate::instances::folder_base(&name);
            if !valid_world(&new_folder) {
                return Err(CoreError::BadArgs("Недопустимое имя мира".into()));
            }
            let _rel = c.relocate_lock.read().await;
            let lock = c.instance_lock(&instance);
            let _op = lock.lock().await;
            let (i, src) = world_dir(&c, &instance, &world)?;
            idle(&c, &i)?;
            let dst = src.with_file_name(&new_folder);
            if dst != src {
                if dst.exists() {
                    return Err(CoreError::BadArgs(
                        "Мир с таким именем уже существует".into(),
                    ));
                }
                std::fs::rename(&src, &dst)
                    .map_err(|e| CoreError::msg(format!("Не удалось переименовать мир: {e}")))?;
            }
            Ok(json!({ "instance": instance, "old": world, "world": new_folder }))
        },
    );
    r.register(
        "instances.worlds",
        P::InstancesRead,
        false,
        |c, a| async move {
            #[derive(Deserialize)]
            struct A {
                instance: String,
                #[serde(default = "yes_stats")]
                stats: bool,
            }
            fn yes_stats() -> bool {
                true
            }
            let A { instance, stats } = args(a)?;
            let i = instance_by_id(&c, &instance)?;
            let saves = i.game_dir(&c.instances_root()).join("saves");
            let worlds = tokio::task::spawn_blocking(move || list_worlds(&saves, stats))
                .await
                .map_err(|e| CoreError::msg(e.to_string()))?;
            Ok(json!(worlds))
        },
    );
}

#[cfg(test)]
mod world_tests {
    use super::*;

    #[test]
    fn worlds_are_plain_folders_with_level_dat() {
        assert!(valid_world("New World") && valid_world("Мир 2"));
        assert!(!valid_world("../x") && !valid_world(".hidden") && !valid_world("a/b"));
        assert!(!valid_world("C:x") && !valid_world("  "));
        let d = std::env::temp_dir().join(format!("fl-worlds-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(d.join("A")).unwrap();
        std::fs::write(d.join("A/level.dat"), b"x").unwrap();
        std::fs::create_dir_all(d.join("not-a-world")).unwrap();
        let w = list_worlds(&d, true);
        assert_eq!(w.len(), 1);
        assert_eq!(count_worlds(&d), 1);
        assert_eq!(w[0]["id"], "A");
        assert!(list_worlds(&d.join("missing"), true).is_empty());
        assert_eq!(count_worlds(&d.join("missing")), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
