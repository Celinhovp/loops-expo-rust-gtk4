<p align="center"><a href="https://joinloops.org" target="_blank"><img src="https://raw.githubusercontent.com/joinloops/art/refs/heads/main/loops-logo-opticalsmall.png" width="200" alt="Loops Logo" style="border-radius:1rem;"></a></p>

# Loops Desktop (Rust + GTK4 / Flatpak)

Este é um **fork criado em Rust + GTK4 / Libadwaita para Linux em Flatpak** do cliente [Loops](https://loops.video) (vídeos curtos no Fediverso).

O aplicativo foi reescrito nativamente em **Rust** (`rust-core/`) para oferecer inicialização rápida, baixo consumo de RAM e integração completa com o desktop Linux.

## Recursos

- **100% Nativo em Rust + GTK4 / Libadwaita** (sem Python ou Electron em execução).
- **Reprodução de vídeo e áudio via GStreamer / FFmpeg** com suporte a VA-API, controles flutuantes, gestos no trackpad/atalhos de teclado e integração **MPRIS** com o sistema.
- **Tradução local e offline de comentários** com **Argos Translate** (via `ct2rs` / CTranslate2 + SentencePiece), com gerenciador de modelos em Configurações.
- **Feed completo**: *For You*, *Local*, *Seguindo*, *Explorar* (criadores sugeridos, hashtags e vídeos em alta), *Pesquisar*, *Perfil*, *Notificações*, *Mensagens* e *Loops Studio*.

## Como instalar (Flatpak)

1. Baixe o arquivo `loops.flatpak` na página de [Releases](https://github.com/Celinhovp/loops-expo-rust-gtk4/releases).
2. Instale no seu sistema Linux:

```bash
flatpak install --user --bundle loops.flatpak
```

3. Execute pelo menu de aplicativos ou pelo terminal:

```bash
flatpak run org.joinloops.Loops
```

## Como compilar a partir do código-fonte

Certifique-se de ter o Flatpak, `org.gnome.Sdk//51`, `org.gnome.Platform//51` e Rust instalados:

```bash
flatpak run --user --filesystem=host --share=network --env=PATH="$HOME/.cargo/bin:/usr/bin:/bin" --command=cargo org.gnome.Sdk//51 build --release --manifest-path=rust-core/Cargo.toml --features=gtk-ui --bin=loops-gtk
./build-flatpak.sh --install
```

---

## Funding (Upstream)

This project is funded through [NGI Zero Core](https://nlnet.nl/core), a fund established by [NLnet](https://nlnet.nl) with financial support from the European Commission's [Next Generation Internet](https://ngi.eu) program. Learn more at the [NLnet project page](https://nlnet.nl/project/Loops).

[<img src="https://nlnet.nl/logo/banner.png" alt="NLnet foundation logo" width="20%" />](https://nlnet.nl)
[<img src="https://nlnet.nl/image/logos/NGI0_tag.svg" alt="NGI Zero Logo" width="20%" />](https://nlnet.nl/core)

## Supporters (Upstream)

Thanks to the Fastly Fast Forward program, Fastly CDN and Object storage is used by Loops to host and serve Loops video to a global audience of people for free.

[<img src="https://github.com/user-attachments/assets/f1499b1f-c05f-480a-a5d5-dbebcb0e20fd" alt="Fastly Fast Forward logo" width="50%" />](https://www.fastly.com/fast-forward)
