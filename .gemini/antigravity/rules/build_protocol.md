# Protocolo de Build y Rutas de Atlas Launcher

## 1. Ruta única en Disco Local E: (Almacenamiento)
- **`E:\Atlas-Launcher`**: Es el repositorio oficial, espacio de trabajo del código fuente (frontend React + Vite y backend Rust / Tauri) y directorio de compilación (`E:\Atlas-Launcher\src-tauri\target`).
- **Regla de almacenamiento**: Nunca trabajar, compilar ni instalar el proyecto en el disco local `C:`. Tanto la compilación como la instalación local deben residir siempre en el disco local **`E:`** (por ejemplo, instalado en `E:\Atlas Launcher`).

## 2. REGLA CRÍTICA: Nunca compilar con `cargo build --release` a secas
- Si se compila únicamente con `cargo build --release`, Tauri v2 asume modo desarrollo y busca el servidor Vite en `http://localhost:1420` (`devUrl`).
- Al abrir el `.exe` compilado solo con `cargo`, la ventana muestra el error:
  **"Vaya... no se puede obtener acceso a esta página. localhost rechazó la conexión. ERR_CONNECTION_REFUSED"**.
- **Comando OBLIGATORIO para compilar la aplicación:**
  ```cmd
  cmd /c "npm run tauri -- build"
  ```
  Esto ejecuta automáticamente `npm run build` (generando los estáticos en `dist/`) y le ordena a Tauri incrustar el HTML, CSS y JS compilados dentro del propio archivo binario y sus instaladores en `E:\Atlas-Launcher\src-tauri\target\release\bundle\`.

## 3. Subsystem de Windows (Sin consola negra emergente)
- En `src-tauri/src/main.rs`, la cabecera DEBE mantener siempre:
  ```rust
  #![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
  ```
  Esto garantiza que el sistema operativo Windows no abra una segunda ventana de terminal / consola de comandos negra.
