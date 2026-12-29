# okmp4: blueprint

Estado: aprobado el 2026-12-29. Describe el objetivo de v1.0; lo ya implementado está en [ARCHITECTURE.md](ARCHITECTURE.md).

## 1. Producto

Programa de terminal que descarga video en la mejor calidad disponible con solo pegar un enlace.

    okmp4 --src '<url>'

**Promesa:** un comando, cero configuración.

**Usuario:** persona que usa Linux y terminal, y no quiere aprender las opciones de yt-dlp, aria2c y ffmpeg.

### Decisiones cerradas

| Tema | Decisión |
|---|---|
| Nombre | `okmp4` para producto, paquete y comando |
| Meta | Producto open source |
| Plataforma v1.0 | Solo Linux |
| Dependencias externas | Descarga automática, sin preguntar |
| Idioma de CLI, landing y manual | Solo inglés |
| Web | Landing y manual estáticos; no descarga videos |
| Licencia | MIT |
| Documentación | Generada, exigida por CI, redactada junto al código y con ADR |
| Destino por defecto | Carpeta actual |
| Arquitecturas | x86_64 y aarch64 |
| Listas de reproducción | Después de v1.0; en v1.0, un enlace es un video |

### Fuera de alcance en v1.0

- Contenido con DRM.
- macOS, Windows y app de escritorio.
- Extractores propios para sitios concretos.
- Grabación de directos.
- Listas de reproducción.
- Recodificación, salvo la extracción de audio si el formato lo exige.

## 2. Flujo

    URL -> Resolver -> Selector -> Downloader -> Muxer -> archivo final

| Etapa | Entrada | Salida |
|---|---|---|
| Resolver | URL | Título y lista de formatos con URL, cabeceras y códecs |
| Selector | Formatos y preferencias | Un formato completo, o un par video + audio |
| Downloader | Formatos elegidos | Archivos temporales completos |
| Muxer | Archivos temporales | Archivo final |

### Resolver

Se prueba en orden y gana el primero que reconoce la URL:

1. **Direct:** archivo de video, según cabeceras y primeros bytes.
2. **Manifest:** HLS (`.m3u8`) o DASH (`.mpd`).
3. **yt-dlp, sitio conocido:** la URL coincide con un extractor específico.
4. **Generic page:** `<video>`, `og:video`, JSON-LD y manifiestos en el HTML.
5. **yt-dlp, último recurso:** su extractor genérico.

El sitio conocido va antes que la página genérica para no confundir una vista previa con el video real.

### Selector

- Por defecto: mayor resolución, luego FPS, luego bitrate.
- Contenedor: MP4 si los códecs son compatibles; MKV si no.
- `--max 1080p` limita la resolución.
- `--compat` prioriza H.264 y AAC, aunque baje la calidad.

### Downloader

- Rangos HTTP paralelos en archivos directos; segmentos concurrentes en HLS y DASH.
- Concurrencia adaptativa: sube mientras mejora el rendimiento y baja ante errores 429 o 503.
- Una sola conexión si el servidor no admite rangos.
- Reintentos con espera creciente.
- Reanudación con `.part` y un JSON de estado. Se valida con ETag o Last-Modified; si el archivo remoto cambió, empieza de cero.
- El nombre final aparece solo cuando la descarga está completa.
- Si el sitio rechaza la descarga propia, yt-dlp la hace entera.

### Muxer

`ffmpeg -c copy`: une audio y video sin pérdida. No interviene en un archivo directo completo.

## 3. Dependencias externas

| Programa | Cuándo se necesita |
|---|---|
| yt-dlp | Sitios específicos y último recurso |
| ffmpeg | Unir audio y video, segmentos y extracción de audio |
| Deno | Soporte completo de YouTube en yt-dlp |

Reglas de la descarga automática:

- Solo se descarga lo que hace falta y cuando hace falta.
- Se usa primero la versión instalada en el sistema.
- Se guarda en `~/.local/share/okmp4/bin`, sin sudo ni cambios fuera de esa carpeta.
- Solo HTTPS y fuentes oficiales o designadas, con SHA-256 verificado. Si no coincide, se borra y se aborta.
- Siempre se informa en una línea qué se descarga y de dónde.
- `--no-auto-install` lo desactiva.
- yt-dlp se actualiza al detectar un fallo de extracción, y se reintenta una vez. Solo se actualiza la copia de okmp4, nunca la del sistema.

## 4. Interfaz

    okmp4 --src '<url>'                   menú interactivo para elegir la calidad
    okmp4 --src '<url>' --best            mejor calidad, sin preguntar
    okmp4 --src '<url>' --max 1080p       limita la resolución
    okmp4 --src '<url>' --audio           solo audio
    okmp4 --src '<url>' --compat          máxima compatibilidad
    okmp4 --src '<url>' -o <ruta>         destino
    okmp4 --src '<url>' --list            muestra calidades sin descargar
    okmp4 --src '<url>' --cookies-from-browser firefox
    okmp4 doctor                  revisa el entorno
    okmp4 update                  actualiza las dependencias propias

- Progreso con porcentaje, velocidad y tiempo restante; salida simple si no hay terminal.
- Cada error dice qué pasó y qué hacer.
- Códigos de salida distintos para uso incorrecto, red, no soportado, DRM y dependencias.

## 5. Código

    okmp4/
      crates/
        okmp4-core/
          src/{resolver,selector,downloader,muxer,deps}/
        okmp4-cli/
      web/            Astro + Starlight + Tailwind
      docs/

`okmp4-core` no imprime nada: emite eventos de progreso y la CLI los muestra. Eso permite una app de escritorio futura.

| Necesidad | Elección |
|---|---|
| Async y HTTP | tokio, reqwest con rustls |
| Manifiestos | m3u8-rs para HLS; lector propio sobre roxmltree para DASH |
| HTML | scraper |
| CLI y progreso | clap, indicatif |
| Errores y logs | thiserror, anyhow, tracing |
| Pruebas | servidor HTTP propio, porque hay que cortar conexiones a mitad |

## 6. Seguridad y privacidad

- Sin telemetría.
- Los nombres de archivo remotos se limpian para impedir escritura fuera del destino.
- Los programas externos se ejecutan con argumentos separados, nunca mediante una shell.
- Cookies y tokens no aparecen en los logs ni en el estado de reanudación.

## 7. Calidad

- Pruebas contra un servidor HTTP local: con y sin rangos, cortes, 429, redirecciones y archivo cambiado.
- CI sin depender de sitios reales; las pruebas contra sitios van aparte y no bloquean.
- Benchmarks reproducibles contra curl y aria2c. La landing solo publicará cifras medidas.

## 8. Riesgos

| Riesgo | Respuesta |
|---|---|
| Un sitio cambia y deja de funcionar | Actualizar yt-dlp y reintentar |
| Un sitio limita o bloquea la descarga propia | Bajar concurrencia y delegar en yt-dlp |
| No superar a aria2c | Vender simplicidad, no velocidad |
| Reclamos por derechos de autor | Sin DRM, uso responsable documentado y ejemplos con contenido libre |
