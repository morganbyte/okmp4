# okmp4: roadmap

Cada hito termina en algo usable y no se pasa al siguiente sin cumplir su criterio de cierre. Los detalles están en [BLUEPRINT.md](BLUEPRINT.md).

## v0.1: motor directo

- [x] Workspace de Rust, CI, licencia MIT y README
- [x] Detección de archivos directos
- [x] Descarga por rangos paralelos y alternativa de una conexión
- [x] Reintentos, reanudación y concurrencia adaptativa
- [x] Progreso, `-o` y códigos de salida
- [x] Benchmarks contra curl y aria2c

**Cierre:** una descarga interrumpida se reanuda y su SHA-256 coincide con el original. Los benchmarks están documentados, sean favorables o no.

## v0.2: streaming

- [x] Gestor de dependencias con verificación, empezando por ffmpeg
- [x] HLS y DASH, incluido HLS con AES-128 estándar
- [x] Selector de calidad: `--max`, `--compat`, `--list`
- [x] Unión de audio y video sin recodificar
- [x] Detección de DRM con error claro

**Cierre:** un stream HLS y uno DASH de prueba se descargan en su mejor calidad, con audio sincronizado, en un sistema sin ffmpeg previo.

## v0.3: sitios

- [x] Integración con yt-dlp y Deno
- [x] Páginas genéricas
- [x] Delegación a yt-dlp cuando falle la descarga propia
- [x] Actualización y reintento ante fallos de extracción
- [x] `--audio` y `--cookies-from-browser`
- [x] `okmp4 doctor` y `okmp4 update`

**Cierre:** en un Linux limpio, `okmp4 --src '<url>'` funciona con una lista acordada de sitios sin instalar nada a mano. La lista son los sitios más populares; los resultados están en [SITES.md](SITES.md). Cumplido el 2026-12-30, con Vimeo y Reddit como limitaciones conocidas.

## v0.4: distribución

- [ ] Binarios estáticos para x86_64 y aarch64
- [ ] Workflow de release que compile y adjunte los binarios con su SHA-256 a cada tag
- [ ] Script de instalación con verificación
- [ ] Paquete AUR y publicación en crates.io
- [ ] Pruebas en Arch, Debian/Ubuntu y Fedora
- [ ] Autocompletado para bash, zsh y fish

**Cierre:** se instala con un comando en las tres familias de distribuciones.

## v1.0: lanzamiento

- [ ] Landing en inglés con demo y benchmarks reales
- [ ] Manual: instalación, primera descarga, calidad, audio, reanudación, cookies, errores y límites
- [ ] Referencia de comandos generada desde clap
- [ ] CONTRIBUTING, política de seguridad y plantillas de issues
- [ ] Revisión de errores y mensajes

**Cierre:** alguien ajeno al proyecto instala okmp4 y descarga su primer video usando solo el manual.

## Después de v1.0

Sin compromiso ni orden: listas de reproducción y cola, subtítulos, macOS y Windows, app de escritorio.
