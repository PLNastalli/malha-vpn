fn main() -> anyhow::Result<()> {
    malha_server::cli::main(std::env::args_os())
}
