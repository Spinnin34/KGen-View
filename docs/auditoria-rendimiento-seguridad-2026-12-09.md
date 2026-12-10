# Auditoría de rendimiento y seguridad de KGen View

- **Fecha:** 9–10 de diciembre de 2026
- **Commit de partida:** `b53952761331dfb5a60755da72d52d63b4235b41`
- **Versión:** 1.2.0
- **Ejecutable medido:** `target/release/kgen-view.exe`
- **SHA-256 de las sondas de imagen, archivo, catálogo y vídeo:** `07B7537E0641A8598817AAF5792B19E48995C649E66792E06EBD92ED8E2D7342`

## Alcance y conclusión

Se midieron cargas de imágenes, ZIP/CBZ, un vídeo H.264 y un catálogo de 100.000 archivos. También se revisaron las rutas de captura y las dependencias relacionadas con los avisos de seguridad. Las sondas no mostraron una regresión de latencia que justifique cambiar los decodificadores o la extracción ZIP.

La medición de memoria necesitaba una corrección: la sonda de imagen leía el commit privado después de liberar el documento decodificado, y por eso informaba unos 6 MiB para una carga cuyo pico real supera los 230 MiB. Ahora toma la muestra mientras el documento sigue vivo y registra por separado el commit privado actual, el máximo de commit durante el proceso y el máximo de memoria residente. Las sondas también guardan PID y CPU acumulada del proceso. Estos son cambios de diagnóstico; no alteran las rutas normales de la aplicación.

Los datos disponibles no permiten acreditar los objetivos de reposo, latencia de entrada de la interfaz, 1.000 navegaciones, reproducción visible, búsqueda de fotogramas ni una captura interactiva completa. Tampoco permiten clasificar las alertas concretas de DevSkim o del antivirus. Esas limitaciones quedan abiertas en lugar de cerrar alertas sin evidencia.

## Equipo y método

- Windows 11 Pro 10.0.26300, compilación `release`, Rust y Cargo 1.99.0, x64.
- AMD Ryzen 7 5700G, 16 procesadores lógicos; AMD Radeon Graphics integrada, controlador 31.0.21925.1001.
- Una pantalla de 1920 × 1080. La memoria visible del sistema era aproximadamente 27,8 GiB, con 7,75 GiB libres al consultar el equipo. No es el equipo de referencia de 4 GB.
- Cada muestra de imagen, vídeo o archivo comprimido inicia un proceso nuevo. La caché de archivos de Windows no se vació. Se usaron 10 procesos por imagen/catálogo y 20 por vídeo/archivo comprimido.
- La captura se midió en 10 procesos por ruta en el escritorio virtual 1920 × 1080. El probe conserva el DIB en memoria y no escribe una imagen.
- Las vistas previas se limitan a 1920 × 1080; la carga original conserva la resolución completa. CPU es tiempo acumulado de proceso durante toda su vida, no porcentaje de uso ni medición de reposo.
- `private_bytes` es el commit privado en el punto de muestreo; `peak_private_bytes` es el máximo de commit privado durante la vida del proceso y `peak_working_set_bytes` el máximo residente. Windows define `PrivateUsage` como commit actual, `PeakPagefileUsage` como máximo de commit y `PeakWorkingSetSize` como máximo residente ([documentación de Microsoft](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters_ex)).

Los resultados completos por muestra quedaron en `target/performance-audit-*-2026-12-09.json` dentro del espacio de trabajo; `target/` está ignorado por Git. Las cifras siguientes resumen esas muestras. Para repetirlas, consulta los comandos de [reproducción](performance.md#reproducir-mediciones) y usa los mismos fixtures del directorio `target/performance-fixtures`.

## Imágenes

### Vista previa

Mediana y p95 de latencia, y mediana de memoria por proceso:

| Fixture | Latencia p50 / p95 | CPU p50 / p95 | Commit privado actual | Pico de commit privado | Pico residente |
|---|---:|---:|---:|---:|---:|
| JPEG 2 MP | 20,8 / 21,5 ms | 46,9 / 62,5 ms | 13,2 MiB | 13,3 MiB | 23,4 MiB |
| PNG 2 MP | 29,4 / 30,1 ms | 62,5 / 78,1 ms | 13,3 MiB | 13,3 MiB | 23,3 MiB |
| JPEG 24 MP | 157,6 / 160,7 ms | 187,5 / 203,1 ms | 12,3 MiB | 51,2 MiB | 61,1 MiB |
| PNG 24 MP | 287,5 / 291,8 ms | 328,1 / 328,1 ms | 11,9 MiB | 12,7 MiB | 22,4 MiB |
| JPEG 60 MP | 344,7 / 347,4 ms | 375,0 / 390,6 ms | 13,1 MiB | 34,0 MiB | 44,0 MiB |
| PNG 60 MP | 699,1 / 713,0 ms | 734,4 / 750,0 ms | 12,7 MiB | 13,7 MiB | 23,2 MiB |

La diferencia entre el commit actual y su pico en JPEG se debe a asignaciones temporales de reducción nativa que ya se liberaron al tomar la muestra. Las seis medianas están cerca de las referencias locales anteriores; estas ejecuciones no son una comparación controlada que permita atribuir cambios al código.

### Vista previa visible

El harness abre la ventana y mide desde que se encola la carga hasta que Direct2D dibuja la imagen. Se repitió 10 veces por fixture; la caché del sistema operativo permaneció activa.

| Fixture | `final_preview_ready` p50 / p95 | `first_visible_cold` p50 / p95 |
|---|---:|---:|
| JPEG 24 MP | 530,2 / 546,4 ms | 532,1 / 548,3 ms |
| PNG 24 MP | 937,2 / 1.183,8 ms | 939,3 / 1.185,4 ms |
| JPEG 60 MP | 1.013,4 / 1.059,3 ms | 1.015,4 / 1.062,4 ms |
| PNG 60 MP | 1.182,6 / 1.654,2 ms | 1.184,0 / 1.655,9 ms |

Estas cifras son latencia de carga hasta el primer dibujo, no respuesta a una acción del usuario. Este harness no midió memoria ni CPU del proceso visible. La discrepancia inicial del harness se debía a que intentaba leer el archivo de stderr mientras el visor lo mantenía abierto; se cambió a lectura compartida y entonces pudo capturar los eventos.

### Imagen original

| Fixture | Latencia p50 / p95 | CPU p50 / p95 | Commit privado actual y pico | Pico residente |
|---|---:|---:|---:|---:|
| JPEG 24 MP | 161,1 / 162,8 ms | 203,1 / 203,1 ms | 97,2 MiB | 107,1 MiB |
| PNG 24 MP | 277,9 / 280,6 ms | 312,5 / 312,5 ms | 97,3 MiB | 107,0 MiB |
| JPEG 60 MP | 394,5 / 403,3 ms | 437,5 / 453,1 ms | 234,9 MiB | 244,6 MiB |
| PNG 60 MP | 682,5 / 689,2 ms | 734,4 / 734,4 ms | 235,1 MiB | 244,3 MiB |

La medición original confirma picos cercanos a 235 MiB de commit privado y 244 MiB residentes para 60 MP. El tiempo de CPU puede superar el tiempo de pared porque suma el trabajo de varios hilos.

## Archivos comprimidos y catálogo

| Entrada | Total p50 / p95 | Indexado p50 / p95 | Extracción p50 / p95 | Decodificación p50 / p95 | CPU p50 / p95 | Pico privado / residente |
|---|---:|---:|---:|---:|---:|---:|
| CBZ, 1.000 páginas | 24,5 / 25,3 ms | 14,8 / 15,4 ms | 2,7 / 2,9 ms | 6,1 / 6,6 ms | 62,5 / 78,1 ms | 7,2 / 17,7 MiB |
| ZIP, JPEG 24 MP | 209,0 / 227,2 ms | 1,1 / 1,2 ms | 47,1 / 50,8 ms | 160,3 / 175,3 ms | 250,0 / 265,6 ms | 51,3 / 61,7 MiB |
| ZIP, JPEG 60 MP | 482,8 / 511,6 ms | 1,1 / 1,3 ms | 119,0 / 135,7 ms | 361,3 / 380,4 ms | 515,6 / 562,5 ms | 34,1 / 44,5 MiB |

La espera del lector y del bloqueo por miembro fue 0 ms en estas muestras secuenciales. En los dos ZIP grandes, el tiempo se concentra en decodificación y extracción; no se midió la respuesta visible al recorrer páginas.

El catálogo de 100.000 entradas tardó **127,1 ms p50 / 138,3 ms p95** en 10 procesos. Su commit privado y pico residente medianos fueron **42,1 MiB** y **51,3 MiB**. Es una medición de escaneo, no de 1.000 navegaciones ni de crecimiento sostenido de identificadores.

La medición de navegación del CBZ obtuvo un primer dibujo frío de 579,8 ms y una navegación inmediata con acierto de caché de 14,6 ms en una sola muestra. Se muestrearon aproximadamente 29 MiB de commit privado al inicio y 32 MiB al final, 388 a 387 identificadores y 11 a 12 hilos. Esta muestra única no permite concluir que los recursos se mantengan estables.

Las dos series de 1.000 navegaciones no se completaron: el modo `prefetched` alcanzó el límite de 180 segundos tras 38 navegaciones; el modo `immediate` se detuvo tras 68 cuando la ventana seguía respondiendo en la página 69, pero no aparecieron más eventos de dibujo antes del límite. No se puede separar con esta evidencia si el bloqueo se debe al harness o a la aplicación. Por tanto, el criterio de 1.000 navegaciones sigue pendiente.

## Vídeo

El sondeo de 20 procesos nuevos para H.264 1080p, con salida dummy y sin ventana ni audio, obtuvo **102,6 / 105,5 ms** desde el inicio hasta el primer fotograma decodificado y **27,4 / 28,4 ms** desde `play`. `video_libvlc_load` midió 6,3 / 6,6 ms, crear la instancia 68,7 / 71,7 ms y abrir el medio 2,7 / 3,7 ms. El pico mediano fue **28,9 MiB** de commit privado y **22,0 MiB** residente. El evento de salida visible quedó nulo, como corresponde al modo dummy.

Esto no mide la primera imagen en pantalla, reproducción continua, búsqueda de fotogramas ni miniaturas de la interfaz. Tampoco permite comparar directamente con las mediciones de reproducción visible documentadas anteriormente.

## Captura y hook de teclado

El escritorio virtual medía 1920 × 1080. Se ejecutaron tres lotes de 10 procesos nuevos por ruta, guardando el resultado en un DIB temporal que se descarta al salir. En el binario final (`C853011BF612BB71F6ADD719613E4463C4785D2CFE6EF922A5FD2EADA9A73C41`), DXGI no obtuvo fotograma en 10/10 intentos y BitBlt obtuvo **17,6 ms p50 / 18,3 ms p95**, CPU de proceso **46,9 / 62,5 ms**, pico mediano de commit privado **12,9 MiB** y pico residente **28,7 MiB**. El tiempo incluye la reserva del DIB y la llamada de captura; el CPU incluye el arranque y el resto de vida de cada proceso.

En los dos lotes del binario anterior de la sonda (`A38BD203165365162B60E133BE04FD95C6C413E859701708098050EDEAB06CFF`), DXGI falló 10/10 una vez y completó 10/10 la otra, con **186,1 / 365,3 ms** p50/p95 cuando completó. BitBlt terminó todos los intentos; sus lotes dieron **39,5 / 84,3 ms** y **44,4 / 65,4 ms** p50/p95. La variación y la falta intermitente de fotograma impiden fijar una línea base estable para DXGI o BitBlt con este escritorio. La ruta normal de captura conserva el fallback a BitBlt cuando DXGI falla.

El probe no guardó píxeles en disco. No mide la interfaz de selección, el sombreado, la exportación o el portapapeles. La textura de staging de Direct3D tampoco queda incluida en el presupuesto de memoria de CPU. Como referencia de asignación, un buffer BGRA de 1920 × 1080 ocupa 7,91 MiB y uno de 3840 × 2160 ocupa 31,64 MiB; el código limita cada buffer de captura a 256 MiB. No se midieron una pantalla 4K ni varios monitores.

Las muestras de captura completas están en `target/capture-performance-results.json`.

La inspección estática de `src/platform/screenshot.rs` muestra que el hook de bajo nivel atiende Escape durante una sesión de captura y la combinación reservada Win+Shift+S; comprueba modificadores y publica mensajes de cancelar o activar el atajo. Los eventos que no coinciden con esos casos pasan a `CallNextHookEx`. El proceso residente solo corresponde al servicio de captura habilitado. Esta inspección de código no reproduce comportamiento del binario ni observa actividad de red, archivos o procesos en ejecución.

## Alertas de seguridad

### DevSkim

| Herramienta | Regla/severidad/ubicación | Rama, commit y estado | Clasificación |
|---|---|---|---|
| DevSkim | No disponibles en esta sesión | No disponibles; no se pudo abrir una sesión autenticada del panel Security | **Sin clasificar.** No cerrar como falso positivo. |

El workflow [`.github/workflows/devskim.yml`](../.github/workflows/devskim.yml) publica resultados SARIF de DevSkim. El run [DevSkim #46](https://github.com/Spinnin34/KGen-View/actions/runs/48287875504) terminó correctamente para el commit de partida, pero ese estado no muestra los hallazgos individuales. Faltan los campos de cada alerta para contrastar regla, ubicación y flujo de datos. La documentación de GitHub indica que la vista de alertas depende de los permisos del repositorio ([evaluar alertas de code scanning](https://docs.github.com/en/code-security/how-tos/manage-security-alerts/manage-code-scanning-alerts/assess-alerts)). El usuario confirmó que no tenía datos adicionales disponibles.

### Aviso del antivirus

| Producto/detección | Archivo y SHA-256 | Reproducción | Conclusión |
|---|---|---|---|
| No disponibles | No se pudo identificar instalador o portable ni el archivo detectado | No reproducido en una máquina virtual o entorno aislado | **Sin clasificar.** No atribuir el aviso únicamente a la falta de firma. |

Sin el producto, nombre de detección, archivo y hash no es posible comparar el artefacto con el aviso ni concluir que sea falso positivo. La inspección estática del hook describe el comportamiento esperado, pero no sustituye la reproducción controlada del binario señalado.

### Dependencias

No están instalados `cargo-audit` ni `cargo-deny`; por tanto, esto no es un escaneo exhaustivo. Se contrastaron las versiones fijadas y el uso local de `zip` y `jxl-grid` con las fichas oficiales de RustSec:

| Dependencia fijada | Advisory y alcance | Uso observado | Evaluación |
|---|---|---|---|
| `zip 9.3.0` | [RUSTSEC-2026-0546](https://rustsec.org/advisories/RUSTSEC-2026-0546.html) afecta extracción con `ZipArchive::extract`; corregido desde 9.0.0. | La app usa `ZipArchive::by_index`, valida `enclosed_name` y copia manualmente a un temporal con límite de 512 MiB. No llama `ZipArchive::extract`. | Versión posterior a la corrección y API vulnerable no usada en el flujo revisado. |
| `zip 9.3.0` | [RUSTSEC-2026-0547](https://rustsec.org/advisories/RUSTSEC-2026-0547.html) afecta decodificadores antiguos habilitados por `legacy-zip`; corregido desde 9.0.0. | `Cargo.toml` desactiva funciones por defecto y habilita solo `deflate`. | Versión corregida y función afectada no habilitada. |
| `zip 9.3.0` | [RUSTSEC-2026-0548](https://rustsec.org/advisories/RUSTSEC-2026-0548.html) afecta `ZipStreamReader`/lectura de encabezados locales; corregido desde 9.0.5. | El flujo de la app abre entradas con `ZipArchive::by_index`; no usa `ZipStreamReader`. | Versión posterior a la corrección y API afectada no usada en el flujo revisado. |
| `jxl-grid 0.6.2` vía `jxl-oxide 0.12.6` | [RUSTSEC-2026-0151](https://rustsec.org/advisories/RUSTSEC-2026-0151.html) describe escritura fuera de límites en objetivos de 32 bits; corregido desde 0.6.2. | El bloqueo fija 0.6.2 y el binario auditado es Windows x64. | Versión corregida y plataforma afectada no coincide con este binario. |

Las conclusiones se limitan a las versiones del `Cargo.lock`, las funciones activadas y los caminos de código revisados. No sustituyen un escaneo completo del árbol de dependencias ni cubren otros formatos o plataformas.

## Validación y límites pendientes

- `cargo fmt -- --check`: correcto.
- `cargo check --locked`: correcto.
- `cargo clippy --locked --all-targets -- -D warnings -A clippy::too_many_arguments`: correcto.
- `cargo test --locked -- --test-threads=1`: 108 pasaron, 0 fallaron y 1 prueba quedó ignorada porque requiere un vídeo definido en `KGEN_VIDEO_PREVIEW_TEST_PATH`.
- `cargo build --locked --release`: correcto.
- Los benchmarks actualizaron los campos de CPU/PID y memoria en sus JSON locales. La duración medida no incluye la consulta de memoria. El CPU acumulado incluye el arranque y toda la vida del proceso, por lo que no verifica el objetivo de CPU en reposo.
- En GitHub, los runs para el commit de partida terminaron correctamente: [Windows CI and release #81](https://github.com/Spinnin34/KGen-View/actions/runs/48287875513), [DevSkim #46](https://github.com/Spinnin34/KGen-View/actions/runs/48287875504) y [CodeQL #17](https://github.com/Spinnin34/KGen-View/actions/runs/48369464337). Ninguno valida los cambios locales no publicados de esta auditoría; no se inició una ejecución nueva ni se publicó una release.

Quedan pendientes: acceso a las alertas exactas de GitHub, los datos del antivirus, reproducción y búsqueda de vídeo visibles, medir DXGI durante una captura interactiva, repetir captura en 4K y varios monitores, CPU en reposo, y completar una prueba de 1.000 navegaciones que mida memoria, identificadores y latencia.
