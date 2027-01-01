# PowerData

**PowerData** es una alternativa ligera y de **código abierto** a Microsoft Power BI Desktop, escrita en **Rust** (`egui` / `eframe`) y pensada **especialmente para Linux** (también compila en Windows y macOS).

Permite abrir archivos `.pbix` / `.pbit` y proyectos `.pdata`, conectarse a bases de datos SQL de forma segura, transformar datos al estilo **Power Query**, modelar relaciones y escribir cálculos y consultas **DAX** alineados con la documentación oficial de Microsoft Power BI.

> **¡Abierto a forks y sugerencias!**  
> Este proyecto está en desarrollo activo. Siéntete libre de hacer un **fork**, abrir **issues** o enviar **pull requests**.

---

## Equivalencia con Power BI Desktop (4 vistas + Power Query)

| Vista | Atajo | Qué incluye |
|---|---|---|
| **Informe** | `Ctrl+1` | Lienzo multipágina (crear, renombrar, duplicar, eliminar), 22 visuales, pozos de datos (`Eje X`, `Eje Y`, `Leyenda`, `Filas`, `Columnas`), formato, **tooltips al pasar el cursor** y **filtrado cruzado al hacer clic**. |
| **Datos** | `Ctrl+2` | Cuadrícula tabular virtualizada para inspeccionar tablas cargadas, crear medidas/columnas/tablas DAX y exportar a CSV (UTF-8). |
| **Modelo** | `Ctrl+3` | Diagrama entidad-relación interactivo con tarjetas arrastrables, cardinalidad (`*:1`, `1:1`, `1:*`), auto-ordenado e importación automática de claves foráneas (FK). |
| **Consultas DAX** | `Ctrl+4` | Editor al estilo *DAX Query View* (`DEFINE MEASURE` + `EVALUATE` + `ORDER BY`), plantillas rápidas, referencia agrupada de funciones, ejecución con `Ctrl+Enter` y exportación del resultado a CSV. |
| **Editor Power Query** | Ribbon → *Transformar datos* | Lista de consultas, pasos aplicados con reversión, barra de fórmulas estilo M, perfilado de columna en vivo y modales de transformación. |

La barra lateral de **Campos** incluye buscador en tiempo real (tablas, columnas y medidas) y la barra inferior de estado muestra el proyecto activo, conteo de tablas/filas/relaciones, filtros activos con botón **Limpiar filtros** y zoom de interfaz.

---

## Catálogo de funciones implementadas

### 1. Visualizaciones (22 tipos)
- **Comparación y tendencia**: Columnas agrupadas, Columnas apiladas, Columnas 100% apiladas, Barras agrupadas, Barras apiladas, Líneas, Área y Combinado (columnas agrupadas + línea).
- **Parte-todo y flujo**: Circular, Anillos, Embudo (`Funnel`), Rectángulos (`Treemap`) y Cascada (`Waterfall` con barra de total).
- **Relación, tablas y geografía**: Dispersión (`Scatter`), Tabla, Matriz y Mapa coroplético / burbujas (resolución automática de coordenadas de países).
- **Indicadores y filtros**: Tarjeta KPI, Multi-tarjeta, Medidor (`Gauge`), KPI (valor vs. meta y delta %) y Segmentación de datos (`Slicer`) con propagación bidireccional por relaciones.
- **Interacción entre tablas relacionadas**: tanto las medidas DAX como las **columnas directas en Eje Y** se agregan correctamente a través de las relaciones activas del modelo.

### 2. Motor DAX
- **Agregación**: `SUM`, `AVERAGE`, `MEDIAN`, `MIN`, `MAX`, `COUNT`, `COUNTA`, `COUNTBLANK`, `DISTINCTCOUNT`, `COUNTROWS`.
- **Iteradores y ranking**: `SUMX`, `AVERAGEX`, `MINX`, `MAXX`, `COUNTX`, `COUNTAX`, `RANKX`.
- **Contexto y filtros**: `CALCULATE`, `ALL`, `REMOVEFILTERS`, `ALLEXCEPT`, `KEEPFILTERS`, `FILTER`, `SELECTEDVALUE`, `HASONEVALUE`.
- **Relaciones y variables**: `RELATED`, `RELATEDTABLE`, bloques locales `VAR ... = ... RETURN ...`.
- **Inteligencia de tiempo**: `TOTALYTD`, `TOTALQTD`, `TOTALMTD`, `SAMEPERIODLASTYEAR`, `DATEADD`, `DATESYTD`, `PREVIOUSYEAR`, `PREVIOUSQUARTER`, `PREVIOUSMONTH`, `EOMONTH`, `EDATE`, `STARTOFYEAR`, `ENDOFYEAR`, `DATEDIFF`, `YEAR`, `MONTH`, `QUARTER`, `DAY`, `WEEKDAY`, `DATE`, `TODAY`, `NOW`.
- **Tablas y consultas**: `CALENDAR`, `CALENDARAUTO`, `SUMMARIZE`, `VALUES`, `DISTINCT`, `TOPN`, `ROW`, `FILTER`, además de `DEFINE MEASURE ... EVALUATE ... ORDER BY ...`.
- **Lógica, formato, texto y matemáticas**: `IF`, `SWITCH`, `AND`, `OR`, `NOT`, `ISBLANK`, `ISNUMBER`, `ISTEXT`, `DIVIDE`, `IFERROR`, `COALESCE`, `FORMAT`, `UPPER`, `LOWER`, `TRIM`, `LEN`, `LEFT`, `RIGHT`, `MID`, `CONCATENATE`, `SUBSTITUTE`, `CONTAINSSTRING`, `SEARCH`, `FIND`, `REPT`, `EXACT`, `ABS`, `ROUND`, `ROUNDUP`, `ROUNDDOWN`, `CEILING`, `FLOOR`, `SQRT`, `POWER`, `MOD`, `INT`, `LOG`, `LOG10`, `EXP`.

### 3. Power Query y perfilado de datos
- **Encabezados y columnas**: promover/degradar encabezados, cambiar tipos, renombrar, duplicar, quitar, dividir por delimitador, **combinar columnas**, **columna condicional**, columna personalizada (`fx`) e índice.
- **Filas y relleno**: filtrar (12 operadores), ordenar, conservar/quitar primeras y **últimas filas**, **invertir filas**, quitar duplicados/vacíos/errores, rellenar hacia abajo y **rellenar hacia arriba**.
- **Texto y modelado**: recortar, mayúsculas, minúsculas, capitalizar, **limpiar caracteres de control**, **longitud de texto**, agrupar por, **anular dinamización (Unpivot / Unpivot otras columnas)**, **columna dinámica (Pivot)**, combinar (`JOIN`) y anexar (`UNION`).
- **Perfilado de columna**: barra superior con % de valores válidos, vacíos y errores, conteo de distintos/únicos, mínimo, máximo y promedio (configurable entre las primeras 1,000 filas o todo el conjunto).

### 4. Conectores de datos y seguridad
- **Archivos locales y entrada manual**: CSV/TSV/TXT (detección automática de delimitador y codificación UTF-8 / Windows-1252 / UTF-16 LE), Excel/ODS (`.xlsx`, `.xls`, `.xlsm`, `.xlsb`, `.ods`), **JSON** (arreglos de objetos) y pegado manual tipo tabla.
- **Bases de datos SQL** (ejecución en segundo plano sin congelar la UI, **modo solo lectura**, **límite de filas** configurable, detección de **claves foráneas** y TLS verificado en Rust puro vía `rustls` sin `openssl-sys`):
  - **PostgreSQL** (`tokio-postgres` + `tokio-postgres-rustls`)
  - **MySQL / MariaDB** (`mysql_async` + `rustls`)
  - **SQL Server / Azure SQL Database** (`tiberius` con TDS 8.0 / `EncryptionLevel::Strict`, **Microsoft Entra ID** vía `azure_identity` / `az login` / `azd auth login`, token manual y SQL Auth)
  - **SQLite** (`rusqlite` embebido abierto con `SQLITE_OPEN_READ_ONLY`)
- **Protección de credenciales**: los metadatos de perfiles se guardan en `PowerData/db_profiles.json` (permisos `0600` en Unix) y las contraseñas/tokens **solo** se almacenan en el **llavero seguro del sistema operativo** (`Secret Service` en Linux, Keychain en macOS, Credential Manager en Windows). Las fórmulas M, logs `Debug` y archivos `.pdata` nunca incluyen secretos; además, la entrada de cadena de conexión se enmascara y se limpia inmediatamente al aplicarse.

---

## Estado de pruebas de bases de datos

| Motor | Estado | Qué se ha probado | Qué falta por probar |
|---|---|---|---|
| **SQLite** | Probada end-to-end | Test automatizado en `cargo test`: conexión solo lectura, catálogo (tablas y vistas), inferencia de tipos, límite de filas/truncado, `SELECT`/`WITH`, bloqueo de `DELETE`/`DROP`, detección de FKs y `Query::refresh()`. | — |
| **MariaDB** | Probada parcialmente en vivo | En entorno local (`test_clinica` y consulta de usuario): conexión con TLS autofirmado, lectura de catálogo y consulta `information_schema.KEY_COLUMN_USAGE` (devolvió 14 FKs en vivo). Fix de coincidencia insensible a mayúsculas/minúsculas y errores propagados. | Instancias remotas/en la nube con certificado CA válido, carga masiva con truncado y `refresh` tras cambios remotos. |
| **MySQL** | Pendiente de prueba en vivo | Compilación limpia y tests unitarios de URI/seguridad. Comparte conector `mysql_async` con MariaDB. | Conexión contra servidor MySQL 8.x local y nube (TLS verificado, `caching_sha2_password`, carga de datos y FKs). |
| **PostgreSQL** | Pendiente de prueba en vivo | Compilación limpia y tests unitarios de URI (`postgresql://`, `sslmode=verify-full`), TLS y redacción de secretos. | Conexión contra instancia local y nube (Neon / Supabase / RDS), tipos `NUMERIC`/`TIMESTAMPTZ`/`JSONB` y FKs desde `pg_constraint`. |
| **SQL Server / Azure SQL Database** | Pendiente de prueba en vivo | Compilación limpia y tests unitarios de cadenas ADO.NET/`sqlserver://`, configuración TDS 8.0 (`Strict`) y redacción de secretos. | SQL Server local y Azure SQL con Microsoft Entra ID (`az login` / `azd`), token manual, SQL Auth, tipos `datetime2`/`numeric` y FKs desde `sys.foreign_keys`. |

*(Si pruebas alguno de los motores pendientes, abre un Issue o PR indicando la versión del servidor y cualquier ajuste necesario.)*

---

## Compilación y ejecución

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
git clone <URL-de-tu-repositorio>
cd PowerData
cargo run --release
```

Para ejecutar las pruebas unitarias e integración SQLite:

```bash
cargo test
```

---

## Guía rápida de uso

1. **Obtener datos**: desde **Inicio** o el menú superior **Obtener datos**, importa un CSV, Excel, JSON o abre **Base de datos (SQL)...**.
2. **Certificados locales en MariaDB/MySQL**: si usas `localhost` con certificado autofirmado y aparece `UnknownIssuer`, cambia **TLS** a `TLS sin verificar certificado (solo local)`. Para nube/producción deja `Requerido` o `Estricto`.
3. **Transformar**: abre **Transformar datos** para limpiar, pivotar/despivotar, crear columnas condicionales y revisar el **Perfil de columna**; pulsa **Cerrar y aplicar**.
4. **Relacionar**: en **Modelo** (`Ctrl+3`), verifica las FKs importadas o crea relaciones con **+ Nueva relación**.
5. **Explorar con DAX**: en **DAX** (`Ctrl+4`), usa `Plantillas` o escribe `DEFINE MEASURE ... EVALUATE ...` y pulsa `Ctrl+Enter`.
6. **Diseñar el informe**: en **Informe** (`Ctrl+1`), agrega visuales desde el panel derecho, asigna `Eje X` / `Eje Y` (incluso de tablas distintas relacionadas) y haz clic en cualquier barra/segmento para aplicar filtrado cruzado.

---

## Estructura del proyecto

- `src/main.rs` — Aplicación principal, cinta superior, riel de 4 vistas (`Informe`, `Datos`, `Modelo`, `DAX`), barra de estado, buscador de Campos y tema `clean-ui` (oscuro, claro y alto contraste).
- `src/pbix.rs` — Parser y escritor de archivos `.pbix` / `.pbit` y estructuras de informe.
- `src/data/` — Motor tabular (`table.rs`, `value.rs`), importadores (`import.rs`), conectores SQL y llavero (`db/`: `mod.rs`, `profiles.rs`, `sqlite.rs`, `postgres.rs`, `mysql.rs`, `mssql.rs`), transformaciones y perfilado (`transform.rs`, `query.rs`, `expr.rs`) y motor/consultas DAX (`dax.rs`).
- `src/ui/` — Diálogos de importación (`import_dialog.rs`, `db_dialog.rs`), editor Power Query (`query_editor.rs`), cuadrícula virtualizada (`table_grid.rs`), vista de modelo ER (`model_view.rs`) y renderizador de 22 visuales (`visual_renderer.rs`).

---

## Contribuciones, forks y sugerencias

1. Haz un **Fork** del repositorio.
2. Crea una rama para tu cambio (`git checkout -b mi-mejora`).
3. Verifica que todo compile y pase los tests (`cargo test`).
4. Abre un **Pull Request** o comparte tu sugerencia en un **Issue**.
