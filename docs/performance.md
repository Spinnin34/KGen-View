# Rendimiento y arquitectura

## Objetivo

Visor generalista para equipos de 4–8 GB, con fotografía de hasta 60 MP como carga habitual. La presentación es progresiva; la copia al portapapeles y la exportación conservan los píxeles originales y las operaciones aplicadas.

La [auditoría de rendimiento y seguridad del 9–10 de diciembre de 2026](auditoria-rendimiento-seguridad-2026-12-09.md) registra las últimas mediciones y sus límites.

## Responsabilidades

La primera carga de JPEG, TIFF y JPEG-XR de más de 4 MiB intenta obtener una miniatura WIC existente. Si no hay miniatura, solo JPEG-XR prueba la reducción nativa; en el fixture JPEG de 60 MP, la reducción WIC tardó 296 ms, por lo que añadirla antes de la vista normal no era una ruta rápida. Los demás archivos continúan directamente con la decodificación actual; PNG frío no se decodifica dos veces. La miniatura temporal se limita a 512 × 512 píxeles BGRA (1 MiB), vive fuera de `ImageDocument` y se libera cuando llega la vista refinada. El trabajador sigue con la imagen completa sin esperar a que la miniatura se pinte; si la imagen llega antes, la miniatura se descarta.

- `imaging`: identidad y revisión del documento, fuente, metadatos y operaciones geométricas. Decodificación WIC, GIF, SVG, JPEG XL y codificación se separan en módulos.
- `app/controller`: coordinación de ventanas, navegación y servicios. La interfaz es propietaria de los recursos Direct2D; los trabajadores inicializan su propio apartamento COM.
- `resources`: reservas CPU/GPU compartidas y buffers de píxeles inmutables con copia al modificar. Clonar un documento o una instantánea no duplica sus píxeles.
- `mailbox`: un resultado pendiente por servicio; reemplazo y cierre liberan los objetos. Los mensajes Win32 notifican disponibilidad y no transportan punteros propietarios.

El reproductor carga LibVLC en un trabajador solo al abrir un vídeo. LibVLC gestiona el reloj de audio y vídeo, decodifica por hardware cuando está disponible y presenta los fotogramas en una ventana hija. La interfaz interpola el progreso entre las lecturas del reproductor. Mientras se muestran los controles, el temporizador usa un intervalo de 15 ms para seguir el puntero y solo redibuja cuando cambia su estado o la posición visible. Con los controles ocultos, el temporizador reduce la frecuencia y actualiza la línea inferior solo si cambia su posición en píxeles. El volumen lateral se redibuja al cambiar su estado. Estas capas usan superficies pequeñas y no repintan el vídeo. Volver a una foto detiene el reproductor y libera el motor en el trabajador. El catálogo y la precarga de imágenes recorren solo fotos, incluso en carpetas mixtas.

Al abrir un archivo desde fuera del visor con el ajuste automático activo, la ventana se dimensiona antes de mostrarse si el archivo está listo. Tras 700 ms puede mostrarse el estado de carga para archivos lentos. La primera vista previa se calcula para el área útil del monitor y se reutiliza si ya cubre el área visible a su resolución. El reproductor consulta con más frecuencia las dimensiones durante el primer segundo y reduce la frecuencia al obtenerlas.

La navegación conserva únicamente la petición pendiente más reciente. Los cambios de rueda a imágenes que aún no están en caché se agrupan durante 24 ms; los aciertos de caché siguen siendo inmediatos. La precarga secuencial prepara hasta cuatro vistas previas, las dos siguientes, la anterior y la tercera, al tamaño con el que se van a abrir, y entrega cada resultado a la interfaz antes de continuar. Si se abre la imagen que se está precargando, esa decodificación continúa como carga visible en lugar de empezar de nuevo. La imagen que se deja se conserva sin decodificarla otra vez al volver. Cuando falta espacio se descarta la más alejada en la navegación, y un archivo que cambió en el disco se vuelve a leer. El caché de navegación tiene un límite total de 32 MiB, con un máximo de 16 MiB por documento y 8 entradas. Los formatos compatibles precargan fuentes de hasta 64 MiB; SVG se limita a 512 KiB, GIF no se precarga y JPEG XL se limita a 16 MiB y 4 MP. Los miembros ZIP conservan el máximo de extracción de 512 MiB. Las escrituras explícitas usan un servicio que rechaza operaciones solapadas; conversión y guardado comparten además un cerrojo de exportación. El guardado se aplica a la ventana solo si coinciden documento y revisión. La navegación o el cierre solicitados durante un guardado continúan después de completarlo correctamente.

Las transformaciones geométricas se componen en una correspondencia entre coordenadas de pantalla, imagen editada y fuente original. WIC recibe el recorte y la orientación resultantes; las fotografías compatibles se exportan desde esa cadena sin crear primero una copia CPU completa. JPEG convierte la transparencia sobre blanco en bloques de filas.

El arranque abre la barra de música y las novedades fuera del hilo de interfaz. LibVLC se prepara mientras se crean los controles del reproductor. PDFium abre el documento mientras la ventana se maximiza; la altura de cada marcador, que obliga a cargar su página, se calcula por pasos después de mostrar la primera. El índice de un ZIP o CBZ usa solo el directorio central y no lee la cabecera de cada miembro.

Al ampliar o mover una imagen sin editar cuyos píxeles ya están completos en memoria no se vuelve a decodificar el archivo.

## Presupuestos y límites

| Recurso | Límite por proceso |
|---|---:|
| Reservas CPU controladas, incluidas tareas activas | 512 MiB |
| Texturas de imagen Direct2D | 64 MiB |
| Vista previa o región solicitada | 32 MiB |
| Caché de vistas previas | 32 MiB, 8 entradas y 16 MiB por documento; origen de hasta 64 MiB |
| Caché de fotogramas compuestos GIF | 32 MiB |
| Trabajadores internos JPEG XL | 2 |

El historial guarda operaciones, no instantáneas de fotografías. Los buffers compartidos se contabilizan una sola vez y las reservas se liberan con su último propietario. Los presupuestos miden reservas de datos controlados; las asignaciones internas de WIC, resvg, Direct2D y los controladores se observan aparte en las métricas del proceso. JPEG XL reserva un límite conservador para su rastreador de asignaciones.

La cancelación es cooperativa. Algunos códecs solo permiten recuperar el control después de terminar una llamada nativa; la interfaz sigue disponible mientras tanto. GIF conserva un decodificador secuencial y fotogramas recientes; retroceder más allá de su caché requiere recomponer desde el principio. Las dimensiones, número de páginas y límites de entrada mantienen sus comprobaciones de seguridad.

## Captura local de tiempos

En la captura de 30 procesos por imagen del 6 de diciembre de 2026, los tiempos de vista previa fueron:

| Archivo | Mediana | p95 |
|---|---:|---:|
| JPEG 2 MP | 22 ms | 25 ms |
| PNG 2 MP | 31 ms | 32 ms |
| JPEG 24 MP | 165 ms | 172 ms |
| PNG 24 MP | 301 ms | 308 ms |
| JPEG 60 MP | 362 ms | 368 ms |
| PNG 60 MP | 727 ms | 747 ms |

Cada muestra decodifica en un proceso nuevo; la caché del sistema operativo permanece activa.

El catálogo de 100.000 archivos escaneó la carpeta en 134 ms de mediana y 138 ms de p95, con un máximo de 53 MiB de memoria residente en esas 10 muestras. La navegación del catálogo se procesa en segundo plano, por lo que su tiempo no bloquea la primera vista previa.

El perfil de PNG de 24 MP atribuyó aproximadamente 348 ms a `copy_pixels` dentro de 364 ms de `decode`. En JPEG de 60 MP, `native_thumbnail` ocupó unos 416 ms de 439 ms. La decodificación nativa del códec es el coste dominante en esos ejemplos; las etapas de cola y dibujo permiten distinguirlo de esperas de la app. La optimización aplicada a navegación aumenta los aciertos de caché sin cambiar directamente ese tiempo de códec.

El sondeo headless de 30 procesos para H.264 1080p midió 323 ms de arranque a primer fotograma decodificado (p95 375 ms), y 255 ms desde `play` (p95 293 ms). La carga de LibVLC tuvo una mediana de 6 ms (p95 7 ms), crear la instancia 62 ms (p95 74 ms) y asociar/iniciar el medio 3 ms (p95 3 ms). La salida dummy estuvo lista en 251 ms (p95 300 ms). Esta medida diagnostica motor y decodificación; no equivale al primer fotograma en pantalla ni se compara directamente con la captura previa de 1.422 ms de salida visible. `video_first_frame` queda disponible para medir ese punto durante una reproducción visible con `KGEN_PERF=1`.

Las comparaciones entre días no son porcentajes de mejora atribuibles al código: el benchmark no vacía la caché del sistema operativo y los procesos posteriores pueden leer los mismos archivos desde memoria. Para comparar cambios, conserva fixtures y equipo, repite varias veces y usa mediana/p95 junto con `first_visible_cache_hit`, `first_visible_cold` y las etapas `KGEN_PERF`.

## Reproducir mediciones

```powershell
cargo build --locked --release
.\scripts\new-benchmark-fixtures.ps1
.\scripts\benchmark.ps1 -Iterations 30
.\scripts\benchmark.ps1 -Iterations 30 -Original -OutputPath target\performance-original.json
.\scripts\benchmark-visible-preview.ps1 -Iterations 30
.\scripts\benchmark-visible-preview.ps1 -ImagePath target\performance-fixtures\photo-60mp-with-thumbnail.jpg target\performance-fixtures\photo-60mp.jpg -Iterations 30
.\scripts\benchmark-catalog.ps1 -Entry target\performance-fixtures\folder-100000\image000000.png -Iterations 10
.\scripts\benchmark-video.ps1 -Video C:\Videos\sample.mp4 -Iterations 10
```

El generador utiliza componentes incluidos en Windows. Crea además `photo-60mp-with-thumbnail.jpg`, una copia con miniatura JPEG EXIF de 512 px para comparar con `photo-60mp.jpg`. `-LargePng` añade PNG de 24 y 60 MP; `-LargeFolders` añade carpetas de 10.000 y 100.000 imágenes mediante grupos de enlaces físicos en un volumen NTFS. Los archivos existentes se conservan.

Las sondas también pueden ejecutarse individualmente:

```powershell
.\target\release\kgen-view.exe --benchmark-image target\performance-fixtures\photo-60mp.jpg | Out-String
.\target\release\kgen-view.exe --benchmark-image target\performance-fixtures\photo-60mp.jpg --original | Out-String
.\target\release\kgen-view.exe --benchmark-fast-preview target\performance-fixtures\photo-60mp-with-thumbnail.jpg | Out-String
.\target\release\kgen-view.exe --benchmark-catalog target\performance-fixtures\folder-100000\image000000.png | Out-String
```

Cada muestra de `benchmark.ps1` abre un proceso nuevo y registra duración, resolución presentada/original y bytes de píxeles. `private_bytes` es el commit privado actual mientras el documento decodificado sigue vivo; `peak_private_bytes` es el máximo de commit privado durante la vida del proceso y `peak_working_set_bytes` el máximo residente. Los sondeos de imagen, archivo, catálogo y vídeo usan `GetProcessMemoryInfo`. Los scripts guardan también el PID y `process_cpu_ms`, CPU acumulada para toda la vida del proceso; ese valor no mide CPU en reposo ni equivale al porcentaje de un núcleo durante la etapa de decodificación. La caché del sistema operativo no se vacía. `benchmark-visible-preview.ps1` abre la imagen en la ventana nativa y resume `fast_preview_visible`, `final_preview_ready` y `decode` con mediana y p95; los tiempos empiezan al encolar la carga, después de crear la ventana. `-ImagePath` permite comparar JPEG con y sin miniatura incrustada. Comparar siempre el mismo archivo, perfil de compilación y equipo. La vista previa y el original hacen trabajos distintos; el informe distingue su calidad.

Para observar los tiempos de carga visibles desde una consola con captura de salida:

```powershell
$env:KGEN_PERF = '1'
.\target\release\kgen-view.exe C:\imagenes\foto.jpg 2> target\viewer-perf.log
Remove-Item Env:\KGEN_PERF
```

El diagnóstico es local y optativo. Registra etapas y consumo reservado, sin rutas ni metadatos de las imágenes. `decode_queue`, `view_queue` y `folder_catalog_queue` miden la espera antes de que el trabajador empiece; `fast_preview_visible` mide desde la petición hasta pintar la miniatura; `final_preview_ready` mide desde la petición hasta pintar el documento refinado; `decode` mide la decodificación de ese documento. `first_visible_cache_hit`/`first_visible_cold` sigue registrando el primer dibujo disponible. También se registran el indexado y extracción ZIP, reducción nativa, copia de píxeles, subida a GPU y exportación.

Para vídeo, el diagnóstico separa `video_queue`, `video_libvlc_load`, `video_instance_create`, `video_media_open`, `video_output_ready` y `video_first_frame`. La salida confirma que LibVLC creó la superficie; el primer fotograma usa el contador de fotogramas presentados por LibVLC. `scripts/benchmark-video.ps1` inicia cada muestra en un proceso nuevo con salidas dummy, sin ventana ni audio. Mide hasta el primer fotograma decodificado y resume mediana y p95 de las etapas. Así se compara el coste del motor sin interferir con el escritorio; la carga visible se mide con `video_output_ready` y `video_first_frame`. Las reservas de imágenes de `KGEN_PERF` no contabilizan las asignaciones internas de LibVLC.

Para medir apertura y navegación de un archivo, repite la captura con un `.zip` o `.cbz` representativo y compara `archive_index`, `archive_extract`, `decode`, `first_visible_cache_hit` y `first_visible_cold` entre ejecuciones.

Para medir la ruta de captura en el escritorio actual sin guardar una imagen, ejecuta `scripts/benchmark-capture.ps1`. Cada muestra inicia un proceso nuevo y compara DXGI con BitBlt; incluye la reserva del DIB temporal y no mide la selección, el sombreado, la exportación ni la subida posterior a la GPU. Usa una sesión de escritorio interactiva y registra resolución, monitores y estado de bloqueo al comparar equipos.

### Perfiles sintéticos ZIP/CBZ

Genera primero las imágenes y después dos archivos reproducibles: un CBZ con muchas páginas pequeñas para medir el índice y la navegación, y un ZIP con fotografías JPEG de 24 y 60 MP para medir extracción y decodificación pesadas.

```powershell
.\scripts\new-benchmark-fixtures.ps1
.\scripts\new-benchmark-archives.ps1 -PageCount 1000
```

Para incluir PNG grandes, que requieren más espacio y tardan más en generarse:

```powershell
.\scripts\new-benchmark-fixtures.ps1 -LargePng
.\scripts\new-benchmark-archives.ps1 -PageCount 1000 -IncludeLargePng
```

Abre cada archivo en la aplicación con `KGEN_PERF=1`, recorre páginas con la rueda y guarda la salida por separado. Repite cada perfil varias veces y compara mediana y p95 de `archive_index`, `archive_extract`, `decode`, `first_visible_cache_hit` y `first_visible_cold`. Registra también el máximo de memoria privada/residente del proceso; `cpu_bytes` y `cpu_peak` solo representan reservas que la aplicación controla. ZIP usa un único lector compartido en caché; la precarga lo libera al cancelarse ante una petición visible. El cambio no añade trabajadores ni presupuestos de memoria.

Los archivos ZIP sintéticos se crean mediante copia por bloques, sin cargar las imágenes completas en memoria. El generador conserva los archivos existentes y también crea controles sueltos con los mismos bytes: `control-many-<PageCount>-pages` y `control-heavy-jpeg`.

Para medir indexado, extracción y decodificación en procesos nuevos, y compararlos con los controles sueltos:

```powershell
cargo build --locked --release
.\scripts\benchmark-archives.ps1 -ArchivePath 'target/performance-fixtures/archives/cbz-many-1000-pages.cbz' -Iterations 20
.\scripts\benchmark-archives.ps1 -ArchivePath 'target/performance-fixtures/archives/zip-heavy-jpeg.zip' -MemberName @('pages/photo-24mp.jpg','pages/photo-60mp.jpg') -Iterations 20
.\scripts\benchmark.ps1 -ImagePath @('target/performance-fixtures/control-many-1000-pages/page00001.png','target/performance-fixtures/control-heavy-jpeg/photo-24mp.jpg','target/performance-fixtures/control-heavy-jpeg/photo-60mp.jpg') -Iterations 20
```

Para medir la rueda, los aciertos reales de caché y el primer dibujo, usa una sesión de escritorio interactiva:

```powershell
.\scripts\benchmark-archive-navigation.ps1 -Path @('target/performance-fixtures/archives/cbz-many-1000-pages.cbz','target/performance-fixtures/control-many-1000-pages/page00001.png') -Mode prefetched -Iterations 20
.\scripts\benchmark-archive-navigation.ps1 -Path @('target/performance-fixtures/archives/zip-heavy-jpeg.zip','target/performance-fixtures/control-heavy-jpeg/photo-24mp.jpg') -Mode prefetched -Iterations 20
```

`immediate` navega al mostrar la primera imagen sin esperar a la precarga; el evento `navigation_cache_hit` o `navigation_cache_miss` registra el resultado real, ya que una página pequeña puede precargarse antes de que llegue la rueda. `prefetched` espera una inserción en caché antes de navegar. Ambos modos registran `first_visible_cache_hit` o `first_visible_cold`, además del pico de memoria privada y residente.

Con `KGEN_PERF=1`, `archive_reader_wait` y `archive_member_lock_wait` separan las esperas de mutex; `archive_zip_read` mide las lecturas/descompresión, `archive_temp_write` las llamadas de escritura, `archive_extract` el total, `decode` la decodificación, `prefetch_decode` el trabajo especulativo y `prefetch_ui_ack` la espera de entrega a la interfaz. Los eventos muestran cancelaciones, fallos e inserciones de precarga. No incluyen rutas ni nombres de miembros.

#### Referencia ZIP/CBZ del 6 de diciembre de 2026

Windows 10.0.26300, 16 procesadores lógicos, Rust 1.99.0, compilación `release`, 20 procesos nuevos por entrada y vista previa de hasta 1920 × 1080. La caché del sistema operativo no se vació. Los controles JPEG y PNG contienen copias idénticas a los miembros de los archivos.

| Entrada | Total p50 / p95 | Indexado p50 / p95 | Extracción p50 / p95 | Decodificación p50 / p95 | Pico residente mediano |
|---|---:|---:|---:|---:|---:|
| CBZ, 1.000 páginas pequeñas | 25,7 / 27,5 ms | 15,2 / 17,6 ms | 3,0 / 3,3 ms | 6,6 / 7,8 ms | 17,0 MiB |
| PNG suelto, control | 6,9 / 8,7 ms | — | — | 6,8 / 8,6 ms | 15,8 MiB |
| ZIP, JPEG de 24 MP | 239 / 259 ms | 1,0 / 1,2 ms | 59 / 68 ms | 179 / 194 ms | 61,0 MiB |
| JPEG suelto de 24 MP, control | 170 / 192 ms | — | — | 169 / 192 ms | 60,4 MiB |
| ZIP, JPEG de 60 MP | 528 / 737 ms | 1,0 / 1,2 ms | 152 / 361 ms | 370 / 414 ms | 43,8 MiB |
| JPEG suelto de 60 MP, control | 367 / 371 ms | — | — | 366 / 370 ms | 43,3 MiB |

En estas ejecuciones secuenciales, `archive_reader_wait` fue 0 ms; no se confirmó contención del lector compartido. En los JPEG grandes dominaron WIC y la E/S temporal: para 60 MP, la mediana fue 370 ms de decodificación y 152 ms de extracción, de los que 93 ms correspondieron a escrituras y 56 ms a lectura del miembro ZIP. El p95 de extracción de 60 MP incluye una muestra de 366 ms; el p90 fue 166 ms. Un buffer fijo de 256 KiB redujo la mediana de extracción de 59 a 56 ms para 24 MP y de 152 a 149 ms para 60 MP en una serie; una segunda variante que ajustaba la asignación al tamaño del miembro volvió a 60 y 157 ms. Como no se confirmó una mejora repetible en ambas cargas, se conservó el buffer original de 128 KiB y no se cambió de códec. La mediana y el p95 de dibujo requieren la sesión interactiva descrita arriba.

## Calidad y aceptación

```powershell
cargo fmt -- --check
cargo clippy --locked --all-targets -- -D warnings -A clippy::too_many_arguments
cargo test --locked
cargo build --locked --release
```

La integración continua de Windows usa Rust 1.99.0 y ejecuta esas comprobaciones. Las pruebas incluyen orientación EXIF, color y transparencia, exportación nativa desde vistas previas, TIFF bajo demanda, GIF, JPEG XL con alfa y regiones, fuentes modificadas externamente, reservas concurrentes, catálogos de 100.000 entradas, vida útil de ZIP y cancelación de vigilancia.

Objetivos para un equipo de referencia con 4 GB, SSD y pantalla 1080p: cambio desde caché p95 de 16 ms o menos; respuesta de interfaz p95 inferior a 50 ms; CPU media en reposo inferior al 0,5 %; ausencia de crecimiento sostenido de memoria o identificadores tras 1.000 navegaciones. La validación en ese hardware y la latencia de entrada requieren una prueba de la aplicación completa; las sondas de decodificación por sí solas no acreditan esos objetivos.

## Resultado local del 11 de noviembre de 2026

Comparación dentro de la misma compilación optimizada, con cinco procesos nuevos por imagen y modo. Las imágenes grandes se presentan como una vista de hasta 1920 × 1080; la decodificación completa conserva todos sus píxeles.

| Imagen | Completa: mediana / pico residente | Vista previa: mediana / pico residente |
|---|---:|---:|
| photo-24mp.jpg | 191 ms / 106 MiB | 178 ms / 60 MiB |
| photo-24mp.png | 306 ms / 106 MiB | 310 ms / 21 MiB |
| photo-60mp.jpg | 435 ms / 244 MiB | 372 ms / 43 MiB |
| photo-60mp.png | 739 ms / 243 MiB | 761 ms / 22 MiB |

El JPEG de 60 MP reduce el máximo residente del decodificador aproximadamente un 82 %. PNG mantiene un tiempo de descompresión similar, con un máximo residente menor. El catálogo de 100.000 imágenes tardó 121 ms en una muestra local; el de 10.000 tardó 17 ms. La batería de 36 pruebas, formato, Clippy y compilación optimizada pasó. La apertura de imágenes también se observó en la ventana nativa.

Estos resultados no acreditan la latencia total de la interfaz ni el comportamiento en un equipo de 4 GB. Los [datos y muestras completos](../artifacts/performance-2026-11-11.json) permiten revisar las cifras.
