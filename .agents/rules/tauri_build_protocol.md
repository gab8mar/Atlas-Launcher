# Protocolo obligatorio de compilación Tauri v2 (Atlas Launcher)

## 1. Nunca compilar Tauri con `cargo build --release` a secas
- Si se compila únicamente con `cargo build --release`, Tauri v2 no activa `custom-protocol` ni incrusta los archivos estáticos de `dist/`, provocando que el ejecutable intente conectarse a `http://localhost:1420` (`devUrl`) y falle con **`ERR_CONNECTION_REFUSED`**.
- **Comando obligatorio** para compilar la aplicación en Windows:
  ```cmd
  cmd /c "npm run tauri -- build"
  ```
  (O `cmd /c "npm run tauri -- build --no-bundle"` si solo se necesita actualizar el ejecutable local sin generar instaladores.)

## 2. Carpeta única en Disco Local E:
- **`E:\Atlas-Launcher`** es la única carpeta válida del proyecto y compilación (`E:\Atlas-Launcher\src-tauri\target\release\atlas-launcher.exe`).
- Nunca crear ni mantener una segunda copia instalada en `E:\Atlas Launcher`.

## 3. Subsystem de Windows
- En `src-tauri/src/main.rs` mantener siempre:
  ```rust
  #![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
  ```
