<div align="center">

<img src="assets/icon.png" alt="Windows QR Reader Icon" width="144" height="144" />

# Windows QR Reader

**Leitor de QR Code rápido, leve e 100% offline para a bandeja do sistema do Windows.**

Escrito em Rust puro com APIs nativas Win32 + DWM (~1 MB de executável, ~9 MB de RAM, zero dependências externas).

<br />

![Demonstração do Windows QR Reader](assets/demo.gif)

</div>

---

## Recursos

- **Sempre na bandeja do sistema (System Tray):** abre silenciosamente ao lado do relógio, sem janela de console e com proteção de instância única.
- **Captura rápida por seleção de área:**
  - **Clique esquerdo** no ícone da bandeja congela a tela (multi-monitor e Per-Monitor DPI V2), escurece o fundo e permite arrastar um retângulo sobre o QR Code (`ESC` ou botão direito cancela).
  - **Clique direito** no ícone abre o menu com **Capturar área da tela**, **Abrir arquivo de imagem...** (`PNG`, `JPG`, `BMP`, `WebP`, `GIF`) e **Sair**.
- **Leitura robusta:** tenta decodificação normal, invertida (QR Code claro em telas em modo escuro) e upscale 2× automático para códigos pequenos.
- **Ações inteligentes por conteúdo:**
  - **Links (`http://`, `https://`, `www.`):** abrir no navegador padrão ou copiar.
  - **Wi-Fi (`WIFI:...`):** exibe SSID, tipo de segurança e senha, permitindo **adicionar a rede diretamente ao Windows** (`netsh wlan add profile` + conexão automática) ou copiar a senha/seleção.
  - **Outros conteúdos (PIX, telefone, e-mail, SMS, vCard, geo, texto):** exibe o texto completo pronto para cópia ou salvamento.
- **Interface moderna (Windows 11 Dark / Fluent):**
  - Seleção parcial de texto com mouse, `Ctrl+A` e `Ctrl+C`.
  - Botões mnemônicos com ícones vetoriais e **tooltips flutuantes** ao passar o mouse.
  - **Copiar inteligente:** copia apenas o trecho selecionado (ou o conteúdo principal se nada estiver selecionado) com feedback visual imediato.
  - **Salvar como...:** pré-definido em `.txt`, com suporte livre a qualquer outra extensão (`.json`, `.csv`, `.md`, etc.).
- **Atualizações pelo GitHub Releases (opcional):**
  - Desativada por padrão (mantém o app **100% offline** até você optar por verificar).
  - Pelo menu do botão direito você pode usar **Verificar atualizações** (manual) ou marcar **Verificar atualizações automaticamente** (verifica a cada 12 horas em segundo plano usando checagem leve por redirect `HEAD` e `ETag` persistido).
  - Quando há nova versão, o ícone da bandeja exibe uma **bolinha laranja** no canto superior direito e só baixa/instala após sua confirmação no diálogo (com validação `SHA-256` contra `SHA256SUMS.txt`, tanto no modo portátil quanto no instalador).
- **Privacidade total:** nenhuma captura de tela, imagem ou conteúdo de QR Code sai da sua máquina.

---

## Download e Instalação

A cada release publicada (tag `v*`), o GitHub Actions gera automaticamente:
- **Instalador Windows (`windows-qr-reader-setup-x64.exe`):** instala por usuário (sem exigir admin), com opção de iniciar com o Windows e atualização silenciosa.
- **Executável Portátil (`windows-qr-reader-portable-x64.exe`):** pronto para rodar de qualquer pasta, com auto-atualização no próprio arquivo.
- **`SHA256SUMS.txt`:** hashes SHA-256 para validação de integridade.

---

## ⚠️ Problemas Conhecidos

### Erro ao salvar em Documentos / Imagens / Área de Trabalho (Acesso Controlado a Pastas)

Se o **Acesso Controlado a Pastas** (proteção contra ransomware do Windows Defender) estiver ativo, o Windows bloqueia o Windows QR Reader de gravar nas pastas protegidas, inclusive quando estão no OneDrive. Nesse caso aparece um erro enganoso, como *"Arquivo não encontrado"* ou *"O sistema não pode encontrar o arquivo especificado"*.

Para confirmar, veja o Visualizador de Eventos em `Microsoft-Windows-Windows Defender/Operational`, Event ID `1123`.

Para resolver, escolha uma das opções:

1. **Pela interface:** Segurança do Windows → Proteção contra vírus e ameaças → Gerenciar proteção contra ransomware → **Permitir um app por meio de Acesso a pastas controladas** → **Adicionar um aplicativo permitido** → *Aplicativos bloqueados recentemente*.
2. **Pelo PowerShell (como Administrador):**

   ```powershell
   Add-MpPreference -ControlledFolderAccessAllowedApplications "$env:LOCALAPPDATA\Programs\WindowsQrReader\qr-reader.exe"
   ```

   Para desfazer:

   ```powershell
   Remove-MpPreference -ControlledFolderAccessAllowedApplications "$env:LOCALAPPDATA\Programs\WindowsQrReader\qr-reader.exe"
   ```

   > O caminho acima é o local padrão do instalador (instalação por usuário). Se você abrir o PowerShell como Administrador com **outra conta**, `$env:LOCALAPPDATA` apontará para o perfil dessa conta; nesse caso, escreva o caminho completo, por exemplo `"C:\Users\<seu-usuário>\AppData\Local\Programs\WindowsQrReader\qr-reader.exe"`.

3. **Ou** salve em uma pasta não protegida (por exemplo, `Downloads` ou outra unidade).

> [!NOTE]
> A permissão vale apenas para o **caminho exato** do executável. O executável portátil (`windows-qr-reader-portable-x64.exe`, na pasta onde você o guardou), o build de desenvolvimento (`target\release\qr-reader.exe`) e instalações em outra pasta precisam ser liberados separadamente, cada um com o seu caminho completo.

---

## Como compilar

Requisitos: [Rust](https://rustup.rs/) (toolchain `x86_64-pc-windows-msvc`).

```powershell
# Compilar executável otimizado (~1 MB)
cargo build --release
```

O executável final será gerado em:

```text
target\release\qr-reader.exe
```

## Testes

O projeto conta com testes ponta a ponta que geram imagens reais de QR Code e validam a decodificação e o parsing de links, Wi-Fi (WPA/WPA2/WPA3/WEP/aberta/oculta), telefone, e-mail, SMS, vCard/MeCard, geolocalização, PIX, eventos, Unicode/JSON, modo escuro invertido e baixa resolução:

```powershell
cargo test
```

## Estrutura do projeto

```text
├── .github/workflows/
│   └── release.yml    # Build automático do portátil, instalador e GitHub Release
├── installer/
│   └── setup.iss      # Script Inno Setup do instalador Windows
├── assets/
│   ├── app.ico        # Ícone multi-resolução embutido no .exe
│   ├── icon.png       # Ícone 256×256 para documentação
│   └── demo.gif       # Demonstração animada
├── src/
│   ├── main.rs        # Ponto de entrada, DPI awareness e instância única
│   ├── tray.rs        # Ícone na bandeja (com badge de update), menu e notificações
│   ├── capture.rs     # Overlay de seleção de área multi-monitor
│   ├── dialog.rs      # Janela moderna Windows 11 Dark com tooltips e Salvar como
│   ├── qr.rs          # Decodificação (rqrr), parser, perfil Wi-Fi e testes
│   ├── updater.rs     # Verificador/instalador de atualizações via GitHub + WinHTTP
│   └── win_util.rs    # Utilitários Win32 (clipboard, diálogos de arquivo, ícones)
├── app.manifest       # Manifesto Common-Controls v6 + PerMonitorV2
└── build.rs           # Incorporação do ícone e manifesto no executável
```
