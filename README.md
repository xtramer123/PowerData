# PowerData

**PowerData** es una alternativa ligera y de **código abierto** a Microsoft Power BI Desktop, escrita en **Rust** (`egui` / `eframe`) y pensada **especialmente para Linux** (aunque también compila en Windows y macOS).

El objetivo del proyecto es ofrecer una herramienta nativa, rápida y sin dependencias propietarias para explorar archivos `.pbix` / `.pbit`, importar datos, transformarlos al estilo Power Query, crear medidas y tablas DAX y diseñar informes interactivos directamente en Linux.

> **¡Abierto a forks y sugerencias!**  
> Este proyecto está en desarrollo activo. Siéntete totalmente libre de hacer un **fork**, abrir **issues**, proponer nuevas funciones o enviar **pull requests**. Toda idea, mejora de rendimiento, nuevo conector o visual será muy bien recibida.

---

## ✨ Características actuales

- **Visor `.pbix` y `.pbit`**: lectura de páginas de informe, visuales y esquema del modelo de datos.
- **Importación de datos**:
  - Archivos **CSV / TSV / TXT** con vista previa, detección/selección de delimitador y codificación.
  - Libros de **Excel** (`.xlsx`, `.xls`, `.xlsm`, `.xlsb`, `.ods`) con selector de hojas.
  - Entrada manual / pegado de datos tipo tabla.
- **Editor de Transformación de Datos (estilo Power Query)**:
  - Promover/bajar encabezados, cambio de tipos, renombrar/eliminar/duplicar columnas, filtros, ordenamiento, eliminación de duplicados/vacíos/errores y más pasos encadenables.
- **Motor DAX**:
  - Creación de **medidas**, **columnas calculadas** y **tablas calculadas** (por ejemplo `SUM`, `IF`, `CALENDAR`, `SUMMARIZE`, `COUNTROWS`, etc.).
- **Tres vistas principales**:
  - **Informe**: lienzo interactivo con múltiples páginas (crear, renombrar, duplicar, eliminar), catálogo de visuales, pozos de datos (Eje X, Eje Y con agregaciones, Leyenda, Filas, Columnas), formato y filtros cruzados.
  - **Datos**: cuadrícula tabular para inspeccionar tablas cargadas y **exportar cualquier tabla a CSV (UTF-8)**.
  - **Modelo**: diagrama visual de tablas y relaciones.

---

## 🛠️ Compilación y ejecución

Solo necesitas tener instalado **Rust** (mediante [rustup](https://rustup.rs/)).

### Dependencias del sistema en Linux

Al usar `eframe` (ventana gráfica) y `rfd` (diálogos nativos de archivos), asegúrate de tener las librerías necesarias según tu distribución:

**Debian / Ubuntu:**

```bash
sudo apt update
sudo apt install -y build-essential pkg-config libgtk-3-dev libxkbcommon-dev libwayland-dev libgl1-mesa-dev
```

**Arch Linux / CachyOS:**

Los paquetes no llevan sufijo `-devel` (las cabeceras vienen incluidas en el paquete principal), `pkg-config` lo provee `pkgconf` (incluido en `base-devel`) y `mesa-libGL` corresponde a `mesa` + `libglvnd`:

```bash
sudo pacman -S --needed base-devel pkgconf gtk3 libxkbcommon wayland mesa libglvnd xdg-desktop-portal
```

*(Nota: en este proyecto `rfd` 0.15 usa `xdg-desktop-portal` mediante `ashpd` por defecto en lugar de enlazar directamente con GTK3, por lo que `gtk3` solo es necesario si se activa esa feature.)*

**Fedora:** instala `gtk3-devel`, `libxkbcommon-devel`, `wayland-devel` y `mesa-libGL-devel`.

### Compilar y ejecutar

```bash
git clone https://github.com/glimp-ly/PowerData.git
cd PowerData
cargo run --release
```

Para ejecutar las pruebas unitarias:

```bash
cargo test
```

---

## 📁 Estructura del proyecto

- `src/main.rs` — Aplicación principal, cinta superior, paneles de Campos/Visualizaciones y vistas Informe/Datos/Modelo.
- `src/pbix.rs` — Parser de archivos `.pbix` / `.pbit` y estructuras de informe.
- `src/data/` — Motor tabular en memoria (`table.rs`, `value.rs`), importadores (`import.rs`), transformaciones (`transform.rs`, `query.rs`, `expr.rs`) y evaluador DAX (`dax.rs`).
- `src/ui/` — Diálogos de importación (`import_dialog.rs`), editor de consultas (`query_editor.rs`), cuadrícula de datos (`table_grid.rs`), vista de modelo (`model_view.rs`) y renderizador de visuales (`visual_renderer.rs`).

---

## 🤝 Contribuciones, forks y sugerencias

¿Quieres añadir un conector (PostgreSQL, SQLite, Parquet, JSON), mejorar el motor DAX, sumar más tipos de gráficos o pulir la interfaz para tu entorno de escritorio en Linux?

1. Haz un **Fork** del repositorio.
2. Crea una rama para tu cambio (`git checkout -b mi-mejora`).
3. Verifica que todo compile y pase los tests (`cargo test`).
4. Abre un **Pull Request** o comparte tu sugerencia en un **Issue**.
