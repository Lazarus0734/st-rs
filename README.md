# st-rs

A port of the suckless st terminal to Rust, for Wayland and X11.
Written with the help of Claude.

## Features

- Scrollback with the mouse wheel and Shift+PageUp/PageDown
- Mouse selection with automatic copy, Ctrl+Shift+C/V, middle-click paste
- Config file, no recompiling needed (read at startup)

## Requirements

fontconfig, wl-clipboard (Wayland) or xclip (X11)

## Install

    cargo build --release
    sudo install -Dm755 target/release/st-rs /usr/local/bin/st-rs

## Config

`~/.config/st-rs/config.toml`:

    font = "Liberation Mono"
    font_size = 14.0
    foreground = 0xe5e5e5
    background = 0x000000
