use std::path::PathBuf;

use clap::Parser;

use crate::parser::Level;

/// Monitor de logs do Laravel no terminal.
///
/// Rode na raiz do projeto Laravel para abrir a interface com todos os arquivos de
/// storage/logs. Com a saída redirecionada (pipe), --plain ou --no-follow, imprime
/// as linhas formatadas como um tail -f.
#[derive(Parser, Debug)]
#[command(name = "lmon", version, about)]
pub struct Args {
    /// Raiz do projeto Laravel, pasta de logs ou arquivo .log (padrão: diretório atual)
    pub path: Option<PathBuf>,

    /// Nível mínimo a exibir (ex.: warning mostra WARNING e mais graves)
    #[arg(short, long, value_enum, ignore_case = true)]
    pub level: Option<Level>,

    /// Mostra só as entradas que casam com a regex (mensagem, contexto e stack trace)
    #[arg(short, long, value_name = "REGEX")]
    pub grep: Option<String>,

    /// Oculta o stack trace das exceções
    #[arg(long, conflicts_with = "trace_lines")]
    pub no_trace: bool,

    /// Mostra só as N primeiras linhas de cada stack trace
    #[arg(long, value_name = "N")]
    pub trace_lines: Option<usize>,

    /// Máximo de entradas mantidas em memória por arquivo na interface
    #[arg(long, value_name = "N", default_value_t = 5000)]
    pub max_entries: usize,

    /// Saída simples (tail -f formatado) em vez da interface
    #[arg(long)]
    pub plain: bool,

    /// [plain] Quantas entradas mostrar antes de começar a acompanhar
    #[arg(short = 'n', long = "lines", default_value_t = 20)]
    pub lines: usize,

    /// [plain] Imprime as últimas entradas e sai, sem acompanhar o arquivo
    #[arg(long)]
    pub no_follow: bool,

    /// [plain] Desativa as cores (também respeita a variável NO_COLOR)
    #[arg(long)]
    pub no_color: bool,

    /// [jobs] Executável do PHP no host (padrão: o `php` do PATH)
    #[arg(long, value_name = "CAMINHO", conflicts_with = "container")]
    pub php: Option<PathBuf>,

    /// [jobs] Container Docker onde o projeto roda (em vez do PHP do host)
    #[arg(long, value_name = "NOME")]
    pub container: Option<String>,

    /// [jobs] Pasta do projeto dentro do container (padrão: detectada pelo mount)
    #[arg(long, value_name = "DIR", requires = "container")]
    pub workdir: Option<String>,

    /// [jobs] Filas do worker do lmon e filas extras a listar (separadas por vírgula)
    #[arg(long, value_name = "FILAS", value_delimiter = ',')]
    pub queue: Vec<String>,
}
