# Instalador e atualizador do YTune Lite

## Gerar o instalador

Em `lite/` (PowerShell):

```powershell
$env:RUSTUP_HOME='E:\rust\rustup'; $env:CARGO_HOME='E:\rust\cargo'; $env:Path="E:\rust\cargo\bin;$env:Path"
$env:YTUNE_UPDATER_PUBKEY='<sua chave pública>'   # ver abaixo; sem ela o app não instala atualizações
cargo build --release
cargo packager --release -f nsis -c Packager.toml
```

O resultado fica em `lite\target\packages\ytune-lite_<versão>_x64-setup.exe`. Não defina `CARGO_TARGET_DIR`: o `Packager.toml` procura o exe em `target/release`.
- A instalação é por usuário, em `%LOCALAPPDATA%\YTune Lite`, e não pede admin.
- O identificador é `io.github.netottt.ytune-lite`.
- O ícone vem de `assets/icon.ico`.

## O que você precisa fazer (uma vez)

Nada aqui gera nem guarda chave privada. Isso fica com você.

1. **Gerar o par de chaves** fora deste repositório:

   ```powershell
   cargo packager signer generate -w C:\caminho\seguro\ytune-lite.key
   ```

   O comando também funciona com `tauri signer generate`, porque o formato minisign é o mesmo. Ele cria `ytune-lite.key` (privada, com senha) e `ytune-lite.key.pub` (pública).
   - Pode reaproveitar a chave do Lite, se quiser. A pública dele está em `lite/src-tauri/tauri.conf.json`.
2. **Ligar a chave pública ao build:** coloque o conteúdo do `.pub` em `YTUNE_UPDATER_PUBKEY` antes do `cargo build`. Pode ser o texto em base64, igual ao `pubkey` do Tauri, ou o texto puro.
   - Sem essa variável, o app procura atualizações normalmente, mas recusa instalar e avisa "chave pública do atualizador não configurada neste build".
3. **Assinar cada instalador:**

   ```powershell
   $env:CARGO_PACKAGER_SIGN_PRIVATE_KEY = Get-Content C:\caminho\seguro\ytune-lite.key -Raw
   $env:CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD = '<senha>'
   cargo packager --release -f nsis -c Packager.toml   # gera também o .sig ao lado do setup
   ```

4. **Publicar** uma release no GitHub, por exemplo com a tag `lite-updater`, contendo o setup e um `latest.json`:

   ```json
   {
     "version": "0.2.0",
     "notes": "O que mudou (a primeira linha aparece no app)",
     "pub_date": "2026-12-02T00:00:00Z",
     "platforms": {
       "windows-x86_64": {
         "url": "https://github.com/NetoTTT/YTune/releases/download/lite-updater/ytune-lite_0.2.0_x64-setup.exe",
         "signature": "<conteúdo do arquivo .sig>"
       }
     }
   }
   ```

   O formato é o mesmo do `tauri-plugin-updater`. A chave `windows-x86_64-nsis` também é aceita.
5. **Subir a versão** em `Cargo.toml` e em `Packager.toml` a cada release.

## Endereço do latest.json

O app procura o arquivo nesta ordem:

| Ordem | Origem |
|---|---|
| 1 | argumento `--update-url=...` (usado nos testes) |
| 2 | chave `update_url` no `settings.json` do app |
| 3 | padrão `https://github.com/NetoTTT/YTune/releases/download/lite-updater/latest.json` |

O instalador só pode vir de URL `https://`. A exceção é `http://127.0.0.1`, que existe para os testes.

## Como funciona (igual ao Lite)

1. Em Configurações > Sobre, o usuário clica em **Procurar atualizações**.
2. Se houver versão nova, aparece **Instalar e reiniciar**.
3. Ao clicar, o app baixa o instalador para `%TEMP%` e confere a assinatura minisign com a chave pública embutida.
4. Só então roda o instalador em modo passivo (`/P`: só a barra de progresso) e fecha. Se a assinatura não confere, nada é executado.
