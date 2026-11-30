//! mojia-ime-cli: offline maintenance commands.
//!
//! Dictionary compilation deliberately lives here, not in the engine: the
//! engine must be able to serve the first key press immediately.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use mojia_ime_config::Config;
use mojia_ime_core::gear::WordList;
use mojia_ime_core::Dictionary;
use mojia_ime_core::{compile_dict, compile_table_text, parse_dict_settings, save_compiled_dict};

mod data;
mod selftest;
use mojia_ime_ibus::dict::{data_dir, deployed_names, prism_path, table_path};

/// Minimal dictionary shipped for smoke tests / first run.
const MINI_DICT: &str = include_str!("../../../data/ime/mini.dict.yaml");

#[derive(Parser, Debug)]
#[command(name = "mojia-ime-cli", about = "Mojia maintenance CLI", version = mojia_ime_ibus::VERSION)]
struct Args {
    /// Override the data directory.
    #[arg(long, global = true, env = "MOJIA_IME_DATA_DIR")]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Compile a .dict.yaml into the binary dictionary used by the engine.
    Deploy {
        /// Source .dict.yaml. Defaults to the first file in <data>/dicts/,
        /// creating the bundled mini dictionary when none exists.
        #[arg(long)]
        dict: Option<PathBuf>,

        /// Use the bundled mini dictionary even if other dicts exist.
        #[arg(long)]
        mini: bool,
    },
    /// Show where data lives and whether a dictionary has been deployed.
    Info,
    /// Print the data directory.
    Path,
    /// Manage imported dictionary data.
    Data {
        #[command(subcommand)]
        command: DataCommand,
    },
    /// Talk to ibus-daemon like an application and verify end-to-end input.
    Selftest,
    /// Build the bigram language model used for sentence scoring.
    Grammar {
        #[command(subcommand)]
        command: GrammarCommand,
    },
}

#[derive(Subcommand, Debug)]
enum GrammarCommand {
    /// Train `grammar.bin` from a word-frequency list (`word<TAB>count`).
    Build {
        /// Word list, in rime's `essay.txt` format. Defaults to
        /// <data>/essay.txt.
        #[arg(long, value_name = "FILE")]
        from: Option<PathBuf>,

        /// Output file. Defaults to <data>/grammar.bin.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
enum DataCommand {
    /// Copy rime-ice data files (not its configuration) into the data directory.
    Import {
        /// Directory that contains `cn_dicts/`, `opencc/`, `custom_phrase.txt`, ...
        #[arg(long, value_name = "DIR")]
        from: PathBuf,

        /// Overwrite files that already exist.
        #[arg(long)]
        force: bool,
    },
}

fn main() -> Result<()> {
    let args = Args::parse();
    mojia_ime_config::paths::migrate_legacy_layout();
    let dir = args.data_dir.unwrap_or_else(data_dir);

    match args.command {
        Command::Deploy { dict, mini } => deploy(&dir, dict, mini),
        Command::Info => info(&dir),
        Command::Path => {
            println!("{}", dir.display());
            Ok(())
        }
        Command::Data { command } => match command {
            DataCommand::Import { from, force } => import_data(&dir, &from, force),
        },
        Command::Selftest => selftest::run(),
        Command::Grammar { command } => match command {
            GrammarCommand::Build { from, out } => grammar_build(&dir, from, out),
        },
    }
}

/// One dictionary to compile: the name the engine will load it under and the
/// source file it comes from.
struct DictionarySource {
    name: String,
    path: PathBuf,
}

fn deploy(dir: &Path, dict: Option<PathBuf>, force_mini: bool) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;

    let config = Config::load();
    let dicts_dir = dir.join("dicts");
    let mut sources = Vec::new();

    let primary = match dict {
        Some(path) => Some(path),
        None if force_mini => Some(write_mini_dict(dir)?),
        None => match find_source(&dicts_dir, &config.script_translator.dictionary) {
            Some(path) => Some(path),
            None => first_dict(dir)?,
        },
    };
    if let Some(path) = primary {
        let source = dictionary_source(&path, &config.script_translator.dictionary)?;
        sources.push(source);
    } else {
        sources.push(dictionary_source(&write_mini_dict(dir)?, "mini")?);
    }

    // Every translator instance that binds a dictionary gets its own pair:
    // rime-ice's English word list and custom phrase table live in separate
    // prisms because their codes are not pinyin syllables.
    for (instance, binding) in &config.translators {
        let name = binding.dictionary.trim();
        if name.is_empty() || sources.iter().any(|source| source.name == name) {
            continue;
        }
        match find_source(&dicts_dir, name) {
            Some(path) => sources.push(dictionary_source(&path, name)?),
            None => println!(
                "skipping translator {instance}: dictionary {name:?} not found under {}",
                dicts_dir.display()
            ),
        }
    }

    println!("deploying {} dictionaries:", sources.len());
    let started = std::time::Instant::now();
    let mut entries = 0;
    for source in &sources {
        entries += compile_source(dir, source)?;
    }
    println!(
        "compiled {entries} entries from {} dictionaries in {:.2}s",
        sources.len(),
        started.elapsed().as_secs_f32(),
    );
    Ok(())
}

/// Compile one source file into `<name>.prism.bin` / `<name>.table.bin`.
fn compile_source(dir: &Path, source: &DictionarySource) -> Result<usize> {
    if !source.path.exists() {
        bail!("dictionary source not found: {}", source.path.display());
    }

    let started = std::time::Instant::now();
    let is_table_text = source
        .path
        .extension()
        .and_then(|extension| extension.to_str())
        == Some("txt");
    let compiled = if is_table_text {
        compile_table_text(&source.path)
    } else {
        let root = source.path.parent().unwrap_or_else(|| Path::new("."));
        compile_dict(&source.path, root)
    }
    .with_context(|| format!("compiling {}", source.path.display()))?;

    let (prism, table) = (prism_path(dir, &source.name), table_path(dir, &source.name));
    save_compiled_dict(&compiled, &prism, &table).context("writing compiled dictionary")?;

    // Verify the artifact the engine will actually load.
    let dictionary =
        Dictionary::load(&prism, &table).with_context(|| format!("reloading {}", source.name))?;
    debug_assert_eq!(dictionary.num_tables(), 1);

    println!(
        "  {:<14} {:>7} entries  {:>4} syllables  {:.2}s  ({})",
        source.name,
        compiled.num_entries,
        compiled.syllabary.len(),
        started.elapsed().as_secs_f32(),
        source.path.display(),
    );
    Ok(compiled.num_entries)
}

/// Name and source path for one dictionary file.
///
/// `.dict.yaml` files carry their own `name:`; plain `tabledb` text files
/// (`custom_phrase.txt`) are named after the file stem.
fn dictionary_source(path: &Path, fallback_name: &str) -> Result<DictionarySource> {
    if path.extension().and_then(|extension| extension.to_str()) == Some("txt") {
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(fallback_name)
            .to_string();
        return Ok(DictionarySource {
            name,
            path: path.to_path_buf(),
        });
    }

    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let name = parse_dict_settings(&lines)
        .ok()
        .map(|(settings, _)| settings.name)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| fallback_name.to_string());
    if !fallback_name.is_empty() && name != fallback_name {
        // The engine looks dictionaries up by name, so a mismatch means the
        // configured name will not find this artifact.
        println!(
            "  note: {} declares name {name:?}, but {fallback_name:?} was requested; \
             compiling it as {name:?}",
            path.display()
        );
    }

    Ok(DictionarySource {
        name,
        path: path.to_path_buf(),
    })
}

/// Resolve a dictionary name to a source file under `<data>/dicts`.
///
/// rime's import names look like `cn_dicts/base`; a bare `melt_eng` also has to
/// find `dicts/melt_eng.dict.yaml` and `dicts/custom_phrase.txt`.
fn find_source(dicts_dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = [
        dicts_dir.join(format!("{name}.dict.yaml")),
        dicts_dir.join(name),
        dicts_dir.join(format!("{name}.txt")),
    ];
    for candidate in direct {
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let mut stack = vec![dicts_dir.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let entries = std::fs::read_dir(&directory).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let file_name = path
                .file_name()
                .and_then(|file| file.to_str())
                .unwrap_or("");
            if file_name == format!("{name}.dict.yaml")
                || file_name == format!("{name}.txt")
                || file_name == name
            {
                return Some(path);
            }
        }
    }
    None
}

fn info(dir: &Path) -> Result<()> {
    println!("data dir: {}", dir.display());
    let names = deployed_names(dir);
    if names.is_empty() {
        println!("  no compiled dictionary (run `mojia-ime-cli deploy --mini`)");
    }
    for name in names {
        let prism = prism_path(dir, &name);
        let table = table_path(dir, &name);
        println!(
            "  {name}: prism {} bytes, table {} bytes",
            std::fs::metadata(&prism)
                .map(|meta| meta.len())
                .unwrap_or(0),
            std::fs::metadata(&table)
                .map(|meta| meta.len())
                .unwrap_or(0),
        );
    }
    match first_dict(dir)? {
        Some(path) => println!("  source dict: {}", path.display()),
        None => println!("  source dict: none (run `mojia-ime-cli deploy --mini`)"),
    }
    Ok(())
}

/// Preferred source dictionary in `<data>/dicts`: aggregator first, then
/// `pinyin.dict.yaml`, then the first `*.dict.yaml` in sorted order.
fn first_dict(dir: &Path) -> Result<Option<PathBuf>> {
    data::preferred_dict(&dir.join("dicts"))
}

fn import_data(dir: &Path, from: &Path, force: bool) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let report = data::import_data(from, dir, force)?;
    println!(
        "imported {} dictionaries and {} OpenCC files from {} ({} skipped)",
        report.dicts,
        report.opencc,
        from.display(),
        report.skipped,
    );
    println!("  data: {}", dir.display());
    println!("  next: mojia-ime-cli deploy");
    Ok(())
}

/// Train the bigram model from a word-frequency list.
///
/// rime ships the list as `essay.txt` (word, count) in its shared data
/// directory; it is not part of a user's rime directory, so point `--from` at
/// it explicitly when the data directory does not have a copy.
fn grammar_build(dir: &Path, from: Option<PathBuf>, out: Option<PathBuf>) -> Result<()> {
    let source = from.unwrap_or_else(|| {
        let local = dir.join("essay.txt");
        if local.is_file() {
            local
        } else {
            // rime keeps the word-frequency list in its shared data directory;
            // it is only in a user's rime directory if they copied it there.
            PathBuf::from("/usr/share/rime-data/essay.txt")
        }
    });
    if !source.is_file() {
        bail!(
            "word list not found: {}\n\n\
             Point --from at rime's essay.txt, e.g.\n  \
             sudo cp /usr/share/rime-data/essay.txt {}\n  \
             mojia-ime-cli grammar build",
            source.display(),
            dir.display()
        );
    }
    let output = out.unwrap_or_else(|| dir.join("grammar.bin"));

    let started = std::time::Instant::now();
    let list = WordList::load(&source).with_context(|| format!("reading {}", source.display()))?;
    println!(
        "training on {} words from {}",
        list.words.len(),
        source.display()
    );

    // The list rime ships is traditional; the candidates users see are
    // simplified, so convert when the system OpenCC can do it.
    let opencc = mojia_ime_core::resource::shared_opencc_preset("t2s");
    if opencc.is_none() {
        println!("  note: no libopencc t2s conversion, the model stays traditional");
    }
    let bytes = mojia_ime_core::gear::build_model(&list.words, opencc.as_deref());
    std::fs::write(&output, &bytes).with_context(|| format!("writing {}", output.display()))?;

    let model = mojia_ime_core::gear::BigramModel::load(&output)
        .with_context(|| format!("reloading {}", output.display()))?;
    println!(
        "wrote {} ({} unigrams, {} bigrams, {:.1} MB) in {:.1}s",
        output.display(),
        model.unigrams(),
        model.bigrams(),
        bytes.len() as f64 / (1024.0 * 1024.0),
        started.elapsed().as_secs_f32(),
    );
    Ok(())
}

fn write_mini_dict(dir: &Path) -> Result<PathBuf> {
    let dicts = dir.join("dicts");
    std::fs::create_dir_all(&dicts).with_context(|| format!("creating {}", dicts.display()))?;
    let path = dicts.join("mini.dict.yaml");
    std::fs::write(&path, MINI_DICT).with_context(|| format!("writing {}", path.display()))?;
    println!("wrote bundled mini dictionary to {}", path.display());
    Ok(path)
}
