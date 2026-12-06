//! 只读诊断：解析本地路线或便携路线包，打印执行缓存。
use anyhow::{Context, Result};
use game_helper_core::{library_store::SharedLibraryFile, storage::AppPaths};
use std::path::PathBuf;
fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = PathBuf::from(
        args.next()
            .context("用法：route_json <路线.yaml> [应用目录]")?,
    )
    .canonicalize()?;
    let library = if let Some(root) = args.next() {
        SharedLibraryFile::open(&AppPaths::new(root)?)?
    } else if let Some(root) = path
        .parent()
        .filter(|dir| dir.ends_with("routes"))
        .and_then(|dir| dir.parent())
    {
        SharedLibraryFile::open(&AppPaths {
            root: root.to_owned(),
        })?
    } else {
        SharedLibraryFile::default()
    };
    let source = std::fs::read_to_string(path).context("读取路线失败")?;
    let (route, definitions) = library.import_route(&source)?;
    println!("{}", route.cache_json_with(&definitions)?);
    Ok(())
}
