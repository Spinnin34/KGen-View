<p align="center">
  <img src="resources/kgen-view-logo.png" alt="Logo de KGen View" width="96">
</p>

<h1 align="center">KGen View</h1>

<p align="center">
  <b>Tus fotos, vídeos, cómics y PDF en un solo visor.</b><br>
  Rápido, gratis y hecho para Windows. Sin cuentas, sin anuncios y sin telemetría.
</p>

<p align="center">
  <a href="https://kgen.karmancos.space/descargar"><b>Descargar para Windows</b></a>
  &nbsp;·&nbsp;
  <a href="https://kgen.karmancos.space">Web</a>
  &nbsp;·&nbsp;
  <a href="https://github.com/Spinnin34/KGen-View/releases">Todas las versiones</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/plataforma-Windows%2010%2F11%20x64-0078D4?style=flat-square" alt="Windows 10/11 x64">
  <img src="https://img.shields.io/badge/escrito%20en-Rust-DEA584?style=flat-square&logo=rust&logoColor=white" alt="Rust">
  <img src="https://img.shields.io/badge/licencia-MIT-2ea44f?style=flat-square" alt="Licencia MIT">
</p>

<p align="center">
  <img src="docs/capturas/galeria.webp" alt="Galería de KGen View con las fotos de una carpeta en mosaico" width="900">
</p>

## Un visor, muchos modos

### Fotos

Abre una imagen y recorre su carpeta con las flechas. Pulsa `G` para ver todas las fotos en mosaico, `T` para tener la tira de miniaturas debajo o `L` para mirar de cerca con la lupa. Abre JPEG, PNG, WebP, HEIC, AVIF, JPEG XL, SVG, RAW de cámara, Photoshop y [muchos formatos más](#formatos).

<table>
  <tr>
    <td width="50%"><img src="docs/capturas/foto.webp" alt="Foto abierta con la tira de miniaturas debajo"></td>
    <td width="50%"><img src="docs/capturas/lupa.webp" alt="Lupa ampliando el centro de una flor"></td>
  </tr>
  <tr>
    <td><b>Tira de miniaturas</b> · <code>T</code><br>Salta a cualquier foto sin salir de la que estás viendo.</td>
    <td><b>Lupa</b> · <code>L</code><br>De 1,5 a 16 aumentos, justo donde tienes el ratón.</td>
  </tr>
</table>

### Vídeo

Reproduce MP4, MKV, WebM, MOV, AVI y otros formatos con los controles sobre la imagen. Pasa el ratón por la línea de tiempo y verás cada momento antes de saltar a él. Continúa donde lo dejaste, carga subtítulos, repite un tramo, prepara una lista o deja el vídeo en una ventana pequeña mientras haces otra cosa.

<p align="center">
  <img src="docs/capturas/video.webp" alt="Vídeo con los controles y la vista previa de la línea de tiempo" width="900">
</p>

### Cómics

Abre un CBZ o un ZIP sin descomprimirlo. Léelo a doble página, de derecha a izquierda si es manga, y continúa la próxima vez por donde lo dejaste.

<p align="center">
  <img src="docs/capturas/comic.webp" alt="Cómic CBZ abierto a doble página" width="900">
</p>

### PDF

Lee a una o dos páginas, busca un texto y ve todos los resultados al lado, resalta, subraya, tacha o cambia el color de las letras en seis colores y rellena formularios. El modo noche oscurece las páginas y respeta las fotos.

<table>
  <tr>
    <td width="50%"><img src="docs/capturas/pdf.webp" alt="PDF a doble página con los resultados de una búsqueda"></td>
    <td width="50%"><img src="docs/capturas/pdf-noche.webp" alt="El mismo PDF en modo noche"></td>
  </tr>
  <tr>
    <td><b>Búsqueda</b> · <code>Ctrl + F</code><br>Cada resultado con el texto que lo rodea.</td>
    <td><b>Modo noche</b><br>Para leer a oscuras sin perder los colores de las fotos.</td>
  </tr>
</table>

### Comparar y organizar

Encuentra la mejor foto y despeja la carpeta sin abrir otro programa.

<p align="center">
  <img src="docs/capturas/comparar.webp" alt="Dos versiones de una foto separadas por una cortina" width="900"><br>
  <b>Compara dos imágenes</b> · <code>C</code> y <code>V</code><br>
  En paralelo o con una cortina que mueves con el ratón.
</p>

<table>
  <tr>
    <td width="50%"><img src="docs/capturas/seleccion.webp" alt="Galería con fotos marcadas para mantener y para descartar"></td>
    <td width="50%"><img src="docs/capturas/duplicados.webp" alt="Grupos de fotos duplicadas"></td>
  </tr>
  <tr>
    <td><b>Selección rápida</b> · <code>P</code> y <code>X</code><br>Marca las que te quedas y las que no, y muévelas todas a la vez.</td>
    <td><b>Duplicados</b><br>Encuentra copias aunque cambien el tamaño, el formato o la calidad.</td>
  </tr>
</table>

### Herramientas a mano

<table>
  <tr>
    <td width="33%"><img src="docs/capturas/texto.webp" alt="Texto copiado de una imagen"></td>
    <td width="33%"><img src="docs/capturas/cuentagotas.webp" alt="Cuentagotas con el código de un color"></td>
    <td width="33%"><img src="docs/capturas/convertir.webp" alt="Ventana para convertir el formato de una imagen"></td>
  </tr>
  <tr>
    <td><b>Copia texto de una imagen</b> · <code>O</code><br>Arrastra sobre las palabras y pégalas donde quieras. Todo ocurre en tu PC.</td>
    <td><b>Cuentagotas</b> · <code>K</code><br>Un clic copia el color en HEX, RGB o HSL.</td>
    <td><b>Convierte y reduce</b><br>Cambia el formato o el tamaño y quita los datos de cámara y ubicación.</td>
  </tr>
</table>

También recorta, gira, ajusta el color y [amplía fotos hasta 4 veces con IA](#reescalado-opcional-con-kgen-esgan) en tu propio equipo, con modelos que se descargan aparte.

### Captura, graba y controla la música

Funcionan desde cualquier programa, sin tener el visor abierto. Se activan al instalar o en **Opciones**.

<table>
  <tr>
    <td width="50%"><img src="docs/capturas/captura.webp" alt="Barra de capturas y zona seleccionada"></td>
    <td width="50%"><img src="docs/capturas/grabacion.webp" alt="Grabación de una zona de la pantalla"></td>
  </tr>
  <tr>
    <td><b>Capturas</b> · <code>Win + Mayús + S</code><br>La imagen se copia y se guarda a la vez.</td>
    <td><b>Grabación</b> · <code>Win + Mayús + R</code><br>En MP4 con el sonido del PC y tu voz, o en GIF.</td>
  </tr>
</table>

<p align="center">
  <img src="docs/capturas/musica.webp" alt="Barra flotante de música con portada y botones" width="520"><br>
  <b>Barra de música</b><br>
  Pausa o cambia de canción sin salir de lo que estás haciendo.
</p>

### Claro u oscuro

Sigue el tema de Windows o elige el tuyo. La interfaz está en español y en inglés.

<p align="center">
  <img src="docs/capturas/temas.webp" alt="La misma galería en tema oscuro y en tema claro" width="900">
</p>

## Instálalo en menos de un minuto

1. [Descarga el instalador](https://kgen.karmancos.space/descargar) y ábrelo. No pide permisos de administrador.
2. Sigue el asistente y, al terminar, elige qué quieres activar.
3. Pulsa **Empezar**.

<p align="center">
  <img src="docs/capturas/bienvenida.webp" alt="Bienvenido a Karmancos" width="400">
  &nbsp;
  <img src="docs/capturas/opciones.webp" alt="Opciones iniciales de KGen View" width="400">
</p>

Después se actualiza con un botón. Los detalles están en [Instalación](#instalación).

## Hecho para Windows

KGen View es una aplicación Win32 nativa escrita en Rust. Decodifica con Windows Imaging Component (WIC) y dibuja con Direct2D, sin navegador ni WebView dentro. Las fotos se quedan en tu equipo: consulta [Privacidad y red](#privacidad-y-red).

## Todas las características

<details>
<summary><b>Ver la lista completa</b></summary>

- Interfaz nativa, compacta y adaptada a pantallas con escalado DPI.
- Modo oscuro, modo claro y seguimiento del tema del sistema.
- Cambio de idioma entre español e inglés.
- Arrastrar y soltar, apertura desde el Explorador y apertura por línea de comandos.
- Navegación circular por las imágenes en el orden de la vista de la carpeta en el Explorador de archivos. Si la vista no está disponible, las imágenes se ordenan por nombre de forma natural (`imagen2.png` antes de `imagen10.png`). Los vídeos usan su propia lista por nombre.
- Reproducción de vídeos locales y de enlaces directos, con controles flotantes, subtítulos externos, repetición de un tramo, lista, minirreproductor y pantalla completa.
- Apertura de archivos ZIP y CBZ: indexado rápido y extracción bajo demanda mientras se navega por las imágenes.
- Lector PDF con barra de iconos, desplazamiento continuo o doble página, miniaturas, índice, resultados de búsqueda, enlaces, resaltado, subrayado, tachado, color de letra y modo noche.
- Formularios PDF que se rellenan sobre la propia página, extracción de páginas, copia de páginas como imagen, guardado e impresión.
- Al abrir desde el Explorador una imagen dentro de un ZIP, carga el archivo completo y se sitúa en esa imagen.
- Redimensionado automático de la ventana para aprovechar el espacio disponible. Con **Opciones → Mantener el tamaño de la ventana**, desactivada de forma predeterminada, la ventana no cambia al abrir imágenes, vídeos o PDF, y KGen guarda su tamaño, su posición y si estaba maximizada para la próxima vez.
- Zoom con rueda, zoom libre, tamaño real, ajuste a ventana y ajuste al ancho.
- Paneo y pantalla completa.
- Abre la cuadrícula de miniaturas de la carpeta o del ZIP con `G`. **Mosaico** respeta las proporciones de cada foto sin recortarla y muestra el nombre al seleccionar una foto o pasar el puntero. **Detalles** muestra cada imagen completa con su nombre debajo. Cambia de vista con `Tab` o desde la cabecera. La cuadrícula se desplaza suavemente con la rueda. La tira inferior opcional (`T`) vuelve al cerrar la cuadrícula y desliza la selección al cambiar de foto. Las miniaturas se generan en segundo plano.
- Información de la imagen (`I`) con los datos EXIF de cámara, objetivo, exposición, ISO, fecha de captura y GPS. **Abrir en el mapa** muestra la ubicación en OpenStreetMap, en el navegador y solo al pulsarlo.
- Rotación automática según la orientación EXIF en JPEG, TIFF, PNG y WebP.
- Al exportar a JPEG o PNG puedes conservar los datos EXIF. **Opciones → Quitar datos EXIF y GPS al exportar** viene activada, así que las copias no incluyen la cámara ni la ubicación salvo que la desmarques. También aparece en la ventana de conversión. El autor y la descripción editables se guardan siempre.
- **Imagen → Usar como fondo de pantalla** con los modos Rellenar, Ajustar y Centrar. `Ctrl + W` repite el último modo. Se aplican las ediciones pendientes y se guarda una copia, así que puedes mover o borrar el original.
- Cambiar el nombre con `F2` sin perder la posición en la lista de la carpeta.
- **Editar → Ajustes de color** (`A`): brillo, contraste, saturación y gamma con vista previa inmediata. No cambian el archivo abierto; se aplican al guardar o convertir y se pueden deshacer.
- Copiar texto de una imagen (`O`): arrastra sobre la zona o pulsa `Intro` para leerla entera. Usa el reconocimiento de texto de Windows, sin enviar nada fuera del equipo.
- Compara dos imágenes con `C`. Pulsa `V` para alternar entre la vista en paralelo y la cortina. Arrastra el separador o pulsa sobre la foto para ajustar la proporción visible. La franja inferior identifica la imagen abierta (A) y la segunda (B). Las flechas cambian B y la rueda amplía ambas imágenes a la vez. **Ver → Comparar → Elegir otra imagen** permite usar una de otra carpeta.
- Valoraciones de 1 a 5 estrellas (`Ctrl + 1` a `Ctrl + 5`, `Ctrl + 0` las quita) y etiquetas en **Imagen → Etiquetas**. Se guardan en el propio archivo con los campos que muestra el Explorador o, si el formato no los admite, en un archivo `.xmp` a su lado. **Imagen → Filtrar carpeta** limita la navegación a las imágenes con cierto número de estrellas o con una etiqueta.
- Selección rápida de fotos: `P` mantiene, `X` descarta y pasa a la siguiente, `U` quita la marca. Al terminar, **Imagen → Selección rápida** mueve las mantenidas o las descartadas a otra carpeta, o envía las descartadas a la Papelera. Las marcas duran hasta cerrar la ventana y no cambian los archivos.
- Búsqueda de imágenes duplicadas en la carpeta con **Imagen → Duplicados**. Compara el contenido, así que encuentra copias con otro tamaño, formato o compresión. Muestra los grupos en la cuadrícula, con la de más calidad primero, y puede marcar el resto como descartadas para moverlas o borrarlas.
- Memoria opcional del zoom y la posición en **Ver → Recordar zoom y posición**: la de cada imagen, también en la siguiente sesión, o la misma al pasar de una a otra. Se guarda solo en este equipo, y **No recordar** la borra.
- Mantén pulsada `L` o activa **Ver → Lupa** para ver el detalle junto al puntero. La lupa indica el aumento y las coordenadas del píxel cuando hay espacio. La rueda cambia el aumento entre 1,5× y 16× sobre el tamaño real o sobre el zoom actual si ya supera el 100 %. El centro de la lupa queda libre de marcas.
- Orden de la carpeta en **Imagen → Ordenar por**: como en el Explorador, nombre, fecha, tamaño o aleatorio, ascendente o descendente. KGen recuerda la elección.
- **Archivo → Recientes** con los diez últimos archivos que has abierto, sin contar los que recorres al navegar. La lista se puede vaciar.
- Modo cómic para CBZ en **Ver → Cómics (CBZ)**: doble página con la portada y las láminas anchas a solas, y lectura de derecha a izquierda, que también invierte las flechas. Cada cómic se abre en la última página que leíste.
- Cuentagotas con `K`: muestra el color bajo el ratón y un clic lo copia en HEX, RGB o HSL, según **Editar → Formato del color**.
- GIF animado y navegación por fotogramas o páginas en documentos multipágina compatibles.
- Rotación de 90°, volteo horizontal y vertical, recorte de selección y deshacer/rehacer.
- Conversión desde **Editar → Convertir formato** a los formatos que Windows tenga disponibles para exportar, con cambio de tamaño en píxeles o porcentaje.
- Panel de conversión flotante, con tema a juego y estado animado durante la exportación.
- Servidor MCP para usar el visor, los modelos y las herramientas desde un asistente de IA, y crear documentos PDF. Consulta [Uso con IA mediante MCP](#uso-con-ia-mediante-mcp).
- Caja de herramientas en la consola con `kgen-cli`.
- Varias instancias independientes para abrir imágenes en ventanas separadas, también desde el Explorador.
- Opción **Ver → Siempre encima** para mantener la ventana activa sobre las demás aplicaciones.
- Guardar como con los codificadores de imagen detectados en Windows Imaging Component (WIC).
- Copiar la imagen o su ruta al portapapeles.
- Actualizaciones desde GitHub: la instalación comprueba versiones al iniciar y muestra un botón para descargar e instalar la publicación más reciente.
- Captura rectangular opcional con atajo global; copia la imagen y la guarda en `Imagenes\KGen` con autor de Windows, fecha UTC, titulo, descripcion y datos de KGen View en el PNG.
- Grabación de pantalla con `Win + Mayús + R`: usa la GPU para codificar en MP4 (o guarda clips cortos en GIF), mezcla el sonido del PC y el micrófono, y deja elegir calidad, resolución y fotogramas.
- Envío a la Papelera de reciclaje con confirmación configurable.
- Presentación con intervalo configurable, fundido entre imágenes, orden aleatorio y recorrido de subcarpetas en **Ver → Opciones de la presentación**.
- Salto automático de archivos dañados o incompatibles durante la navegación.
- Sin telemetría ni WebView; el proceso residente de captura solo se inicia al activar esa función.

En **Opciones → Paleta de iconos (beta)** puedes activar los tonos verdes y tierra de la barra de imágenes. La opción viene desactivada y se guarda entre sesiones.

</details>

## Formatos

**Editar → Convertir formato** muestra los codificadores disponibles en Windows y avisa si el formato no admite el tamaño elegido. También sirve para reducir una copia en su mismo formato.

### Apertura

KGen View abre directamente los siguientes formatos:

| Formato | Extensiones |
|---|---|
| Bitmap | `.bmp`, `.dib` |
| JPEG | `.jpg`, `.jpeg`, `.jpe`, `.jfif`, `.jif`, `.jfi`, `.pjpeg`, `.pjp`, `.jps`, `.mpo` (la primera imagen) |
| PNG | `.png`, `.apng` (el primer fotograma) |
| GIF | `.gif` |
| TIFF | `.tif`, `.tiff` |
| Iconos y cursores | `.ico`, `.cur`, `.icns` |
| Fotos RAW | `.3fr`, `.arw`, `.cr2`, `.cr3`, `.crw`, `.dcr`, `.dng`, `.erf`, `.fff`, `.gpr`, `.iiq`, `.kdc`, `.mef`, `.mos`, `.mrw`, `.nef`, `.nrw`, `.orf`, `.pef`, `.raf`, `.rw2`, `.rwl`, `.sr2`, `.srf`, `.srw`, `.x3f` |
| Photoshop | `.psd`, `.psb` |
| Krita y OpenRaster | `.kra`, `.ora` |
| JPEG 2000 | `.jp2`, `.j2k`, `.j2c`, `.jpc`, `.jpf`, `.jpx` |
| Dibujos de Windows | `.emf`, `.wmf` |
| Formatos antiguos | `.pcx`, `.sgi`, `.rgb`, `.rgba`, `.bw`, `.xbm`, `.xpm`, `.wbmp`, `.otb` |
| WebP | `.webp` |
| Truevision TGA | `.tga` |
| Portable Anymap | `.pbm`, `.pam`, `.pgm`, `.ppm`, `.pnm` |
| QOI | `.qoi` |
| Radiance HDR | `.hdr` |
| OpenEXR | `.exr` |
| Farbfeld | `.ff` |
| AVIF | `.avif`, `.avifs`, si hay un códec WIC compatible en Windows |
| HEIF / HEIC | `.heif`, `.heic`, `.heifs`, `.heics`, `.hif` |
| JPEG XL | `.jxl` |
| SVG | `.svg`, `.svgz` |
| Otros codecs WIC | `.wdp`, `.jxr`, `.hdp`, si el codec está disponible en Windows |
| Texturas | `.dds`, también con BC4 a BC7 |
| Archivos de imágenes | `.zip`, `.cbz` (imágenes compatibles dentro del archivo) |
| PDF | `.pdf` (renderizado, búsqueda de texto, enlaces y formularios habituales) |

TGA, PBM/PAM/PGM/PPM/PNM, QOI, Radiance HDR, OpenEXR, Farbfeld y WebP tienen lectura y escritura integradas en KGen View. HDR y OpenEXR se adaptan al espacio de visualización de 8 bits de la aplicación; al guardarlos desde KGen no se conserva toda la profundidad ni el rango HDR de origen. AVIF, HEIF/HEIC y JPEG XR dependen de los códecs WIC disponibles en Windows. JPEG XL se decodifica dentro de KGen View, sin necesitar un códec adicional del sistema.

De una foto RAW se muestra el JPEG que la cámara guarda dentro, casi siempre a tamaño completo, sin revelar los datos del sensor. Si ese JPEG falta o mide menos de la mitad que la foto, KGen View prueba con el códec RAW de Windows. Los archivos RAW nunca se modifican: las ediciones se guardan como una imagen nueva, y las estrellas y etiquetas van en un archivo XMP junto a la foto.

De Photoshop, Krita y OpenRaster se muestra la imagen acabada, sin capas. Un PSD guardado sin «Maximizar compatibilidad» no la incluye y no se puede abrir. Todos estos formatos son de solo lectura: para guardar, elige otro.

### Vídeo

El instalador y el ZIP portátil incluyen LibVLC 3 para reproducir archivos locales como MP4, MKV, WebM, MOV, AVI, WMV, MPEG, M2TS, FLV, OGV y 3GP. La compatibilidad depende del códec de las pistas y del contenedor. LibVLC usa decodificación por hardware cuando el códec, la GPU y el controlador son compatibles, y puede decodificar por software en los demás casos. La carpeta `vlc` incluye los avisos de licencia y enlaces al código fuente de VideoLAN.

Al encadenar saltos, la barra conserva el último destino y muestra «Buscando…» si tarda en llegar la imagen.

El botón de configuración del reproductor abre un menú corto con una sección por tema. Cada una muestra su valor actual, y los ajustes con `−` y `+` se cambian sin salir del menú. Con el teclado, usa las flechas, `Intro`, `Retroceso` para volver y `Esc` para cerrar.

- **Continuar donde lo dejé:** los vídeos de un minuto o más vuelven a abrirse en el mismo punto. `0` va al principio. Se desactiva en **Opciones**.
- **Reproducción:** velocidad, repetición del vídeo o de un tramo, ir a un momento escrito, como `12:35`, y avance o retroceso de un fotograma. Mantén pulsado el botón izquierdo sobre la imagen para ver el vídeo a 2×; al soltarlo vuelve a la velocidad anterior.
- **Subtítulos:** carga un archivo SRT, ASS, SSA, VTT o SUB, o arrástralo sobre el vídeo. Puedes adelantarlos o retrasarlos y cambiar su tamaño, color, fondo y altura. Los subtítulos ASS conservan los estilos que trae el archivo.
- **Imagen:** formato original, 16:9, 4:3 o 21:9, relleno de la ventana, zoom, giro y volteo. **Rellenar** recorta la imagen para quitar las bandas que añade la ventana; si las bandas forman parte del propio vídeo, usa el zoom. Estos cambios solo duran hasta el siguiente vídeo.
- **Lista:** añade vídeos o arrastra varios a la vez, cambia su orden o mézclalos. La lista tiene prioridad sobre la carpeta, continúa sola hasta el final y no se guarda al cerrar.
- **Minirreproductor:** ventana pequeña y sin bordes, siempre por encima de las demás. Se mueve arrastrando la imagen y cambia de tamaño desde los bordes. `I` lo activa y lo desactiva.
- **Abrir enlace:** reproduce direcciones que llevan directamente a un vídeo o a una emisión, como MP4 o HLS (`.m3u8`). Las páginas web, como las de YouTube, no son enlaces directos y no se pueden abrir.
- **Información técnica:** códecs, resolución, fotogramas por segundo, tasa de bits, audio y HDR, cuando el archivo lo indica.

Las teclas multimedia del teclado o de los auriculares y el panel multimedia de Windows controlan el vídeo abierto.

### PDF

La barra superior solo usa iconos, repartidos a los dos lados; al detener el ratón sobre uno aparece su nombre y su atajo. En ventanas estrechas desaparecen primero los iconos menos usados. El panel lateral reúne las miniaturas, el índice, los resultados de búsqueda y la información del documento, y su ancho se puede cambiar arrastrando el borde.

- **Lectura:** ajuste al ancho o a la página, zoom de 10 a 1600 % con `Ctrl + rueda` sobre el punto del ratón, doble página con o sin portada, giro y modo noche, que conserva las fotos y las zonas que ya eran oscuras. El desplazamiento y los cambios de vista son animados, salvo que Windows tenga las animaciones desactivadas. Cada documento se abre por la última página leída.
- **Búsqueda:** muestra las coincidencias sobre la página y en el panel lateral. Las mayúsculas y las tildes no importan.
- **Texto:** arrastra para seleccionar, haz doble clic para elegir una palabra y usa la barra que aparece para copiar, buscar o marcar en amarillo, verde, azul, rosa, rojo o morado. En la misma barra eliges si el color resalta, subraya, tacha o cambia las letras. Con `H`, `U`, `S` o `C` cada arrastre marca directamente. Haz clic en una marca para cambiar su color o quitarla. Son anotaciones estándar del PDF: el texto original no cambia y se deshacen con `Ctrl + Z`. Sin selección, `Ctrl + C` copia la página actual. Los PDF escaneados sin capa de texto no permiten seleccionar su contenido.
- **Formularios:** los campos de texto, las casillas, los botones de opción y las listas se rellenan sobre la página. `Tab` pasa al siguiente campo de texto y `Ctrl + Z` deshace los cambios.
- **Enlaces:** los internos permiten volver con `Alt + ←`. Los que no usan HTTPS piden confirmación antes de abrirse.
- **Más opciones:** extraer páginas a otro PDF, copiar una página como imagen o guardarla en PNG.

Los PDF se abren en una ventana maximizada, salvo con **Mantener el tamaño de la ventana** activada. **F11** alterna la pantalla completa, donde los controles aparecen al mover el ratón. Los cambios se escriben en el archivo solo al guardar.

El instalador y el ZIP portátil incluyen PDFium para Windows x64 junto con sus licencias y avisos de terceros. La copia portable necesita la carpeta `pdfium` junto a `KGenView.exe`. Los tipos de campo más especializados, como las firmas, se muestran pero no se editan.

Acerca el ratón al borde inferior para ver los controles flotantes. Al alejarlo o dejarlo quieto queda una línea naranja con la posición del vídeo. La línea de tiempo muestra la posición con milisegundos junto al puntero. Al arrastrar, el vídeo muestra fotogramas de la posición elegida. También puedes pulsar una marca para saltar a un capítulo. En **Opciones → Pasar al siguiente de la carpeta** puedes activar la reproducción del siguiente vídeo de la carpeta. Se detiene al terminar el último. Esta preferencia se guarda y es incompatible con **Repetir vídeo**. En **Opciones → Sonidos de interfaz** puedes activar los sonidos del reproductor. La línea de tiempo y el volumen responden al iniciar, mover y soltar el control. La miniatura anterior permanece visible mientras se calcula la siguiente y el tiempo sigue al puntero. La preferencia se conserva entre sesiones. El lateral derecho muestra el volumen vertical de 0 a 200 %, con una marca en el 100 %. Usa la rueda en ese lateral para ajustar el volumen. El ajuste automático adapta la ventana al tamaño y orientación del vídeo dentro del monitor. Alt + izquierda/derecha, la rueda sobre el vídeo, Inicio y Fin recorren el tipo de archivo abierto.

### Exportación

En **Editar → Convertir formato**, elige un formato disponible mediante los codecs integrados de KGen o los codificadores WIC instalados en Windows. La lista incluye formatos comunes como PNG, JPEG, BMP, TIFF, GIF, TGA, QOI, PNM, Radiance HDR, OpenEXR y Farbfeld, además de formatos que WIC aporte en ese equipo. En **Tamaño** puedes conservar las dimensiones, indicar un porcentaje o escribir los píxeles, con la proporción bloqueada o libre. La ventana permite guardar una copia sin cambiar el archivo abierto y muestra una animación mientras se convierte. En imágenes animadas o documentos multipágina se exporta el fotograma visible.

La opción **Guardar como** también ofrece los codificadores disponibles y conserva su comportamiento habitual: la imagen abierta pasa a usar el archivo guardado.

## Atajos de teclado

Activa **Opciones → Captura y grabación de pantalla** y pulsa `Win + Mayús + S`. La barra negra muestra seis botones. Pasa el puntero sobre uno para ver su nombre.

- **Recorte** guarda la zona al soltar el botón del ratón. Un clic sin arrastrar cancela la captura.
- **Pausa y reproducción** alternan entre congelar el escritorio y verlo en directo. También puedes cambiar este ajuste en **Opciones → Congelar capturas**.
- **Pipeta** muestra el color y su código junto al cursor. Un clic copia el valor hexadecimal al portapapeles, reproduce el sonido de captura y cierra la selección.
- **Monitor** prepara la captura de la pantalla donde estaba el cursor al abrir la barra. Pulsa la marca de confirmación para guardarla. También puedes pulsar `Enter` dos veces.
- **Grabar vídeo** abre la barra de grabación en el mismo sitio.
- **Salir** o `Esc` cancela la captura.

Si aparece Recortes sobre otra aplicación, puedes usar **Ctrl + Win + Z**. KGen registra esta segunda combinación cuando mantienes el atajo predeterminado y está libre.

Para conservar **Win + Mayús + S** incluso cuando Windows gestione la combinación, instala KGen View y abre **Opciones → Configurar tipos de archivo predeterminados**. En **MS-SCREENCLIP**, selecciona **KGen View**. También puedes buscar `MS-SCREENCLIP` en las aplicaciones predeterminadas de Windows. La asociación abre el selector de KGen y requiere que **Captura y grabación de pantalla** esté activa. Afecta a otros enlaces de este tipo, incluido Impr Pant si Windows lo usa para abrir Recortes. KGen no procesa parámetros de grabación de vídeo ni devuelve archivos a aplicaciones externas. Para deshacer el cambio, vuelve a elegir Recortes.

Si prefieres mantener la asociación de Windows, la bandeja ofrece **Usar los atajos en aplicaciones de administrador** con autorización temporal. Las pantallas seguras, los contenidos protegidos y algunos juegos en pantalla completa exclusiva pueden limitar las capturas. En juegos prueba el modo ventana sin bordes.

KGen copia la imagen al portapapeles y la guarda como PNG en **Imágenes\KGen** de forma predeterminada. Puedes elegir otro destino en **Opciones → Carpeta de capturas**. El sonido de captura funciona incluso con los sonidos de interfaz desactivados. Al terminar, muestra una notificación de Windows, que abre la captura en KGen View al pulsarla, y reproduce el sonido de confirmación creado con un clic de [Button Sounds](https://buttons.joshwcomeau.com/) de Josh Comeau ([licencia MIT](resources/button-sounds/LICENSE)). En **Opciones → Cambiar atajo de captura** puedes elegir otra combinación, incluida la tecla Windows. **Iniciar capturas con Windows** se configura por separado; la configuración de la primera instalación la activa junto con las capturas o las grabaciones. Al cerrar el visor con la captura activa, un único proceso ligero mantiene el atajo y el icono de la bandeja. Desde ese icono puedes abrir el visor o elegir **Detener capturas y grabación**, que las desactiva. **Archivo → Salir** solo las cierra hasta que vuelvas a abrir el visor o a iniciar Windows.

### Grabar la pantalla

Con **Opciones → Captura y grabación de pantalla** activa, pulsa `Win + Mayús + R` para empezar a grabar la pantalla donde está el cursor y vuelve a pulsarlo para terminar. La captura empieza al momento: KGen guarda en la GPU los primeros fotogramas mientras arranca el codificador. También puedes abrir la barra desde **Opciones → Grabar pantalla**, la bandeja o el botón **Grabar vídeo** de la barra de capturas.

- **Micrófono** y **sonido del PC** se silencian o activan en cualquier momento, también durante la grabación. KGen recuerda la elección. Con el micrófono silenciado, KGen cierra el dispositivo.
- **Elegir zona** graba solo el rectángulo que selecciones y lo marca con un borde rojo.
- **Configurar** abre los mismos ajustes que **Opciones → Configurar grabación**: calidad, resolución, 30, 60 o 120 fotogramas, H.264, HEVC o GIF, cursor y carpeta.
- Arrastra la barra por una zona vacía para moverla. Ni la barra ni el borde aparecen en el vídeo en Windows 10 2004 o posterior.

En **Formato** también puedes elegir **GIF** para clips cortos: sin sonido, a 15 fotogramas por segundo, con el lado largo limitado a 960 píxeles y un minuto como máximo. KGen solo guarda los píxeles que cambian y termina la grabación al llegar al límite.

Los vídeos se guardan como MP4 en **Vídeos\KGen** de forma predeterminada. Un clic en la notificación abre el archivo.

KGen usa el codificador de la tarjeta gráfica cuando está disponible. Windows da prioridad a los hilos de captura y audio cuando el servicio multimedia está disponible. KGen solo superpone el cursor cuando es visible. Si necesita comprimir el vídeo con el procesador, limita la captura a 30 FPS y el lado corto a 1080 píxeles. A 30 FPS, las calidades Equilibrada, Alta y Máxima reservan más datos por fotograma que antes. Los archivos pueden ocupar más.

Cuando el equipo pierde fotogramas de forma continuada, KGen reduce la frecuencia de captura por etapas hasta un objetivo de 15 FPS. La recupera gradualmente al estabilizarse, sin cambiar tus preferencias. Si la imagen permanece estática, KGen reduce el número de cuadros repetidos.

El contenido protegido y las pantallas seguras de Windows no se pueden grabar. Si Windows se apaga o KGen se cierra durante una grabación, primero se completa el archivo. Un corte de luz sí puede dejarlo inservible.

### Barra flotante de música

Abre **Opciones → Barra flotante de música → Activar barra**. Aparece en la esquina superior izquierda de la pantalla principal. Pulsa el título para ampliar o contraer la barra y ver el álbum cuando esté disponible. Pulsa la portada para volver al reproductor o arrastra la barra para moverla. La activación depende de que Windows identifique la aplicación y permita traerla al frente. En navegadores se abre la ventana, sin elegir una pestaña concreta.

- **Solo música (excluir navegadores)** viene marcado. Filtra por el tipo de contenido que comunica Windows y descarta navegadores conocidos, incluso si indican que un vídeo es música. Desmárcalo para admitir sesiones web, vídeos y reproductores que no declaran el tipo.
- **Ocultar hasta acercar el ratón a la esquina** es opcional. Acerca el puntero a los primeros 5 píxeles de la esquina superior izquierda. Al cambiar de canción, la barra reaparece durante tres segundos en su posición inicial. Mientras el puntero esté sobre la barra, seguirá visible. Cada vez que lo retires, volverá a contar tres segundos antes de ocultarse.

Los botones permiten retroceder, pausar o reanudar y pasar a la siguiente canción. Los controles que el reproductor no admite quedan atenuados. La barra permanece disponible en pausa y se oculta al detener o cerrar la sesión. KGen recuerda las opciones al cerrar el visor. Desmarca **Activar barra** para cerrar el proceso de música. Funciona independientemente de las capturas.

### Atajos

| Acción | Atajo |
|---|---|
| Abrir archivo | `Ctrl + O` |
| Buscar en el PDF / resultado siguiente / anterior | `Ctrl + F` / `F3` / `Mayús + F3` |
| Copiar selección o texto de la página PDF | `Ctrl + C` |
| Guardar cambios PDF / guardar como | `Ctrl + S` / `Ctrl + Mayús + S` |
| Imprimir PDF | `Ctrl + P` |
| Página PDF anterior / siguiente | `←` / `→` |
| Avanzar o retroceder una pantalla del PDF | `AvPág` o `Espacio` / `RePág` o `Mayús + Espacio` |
| Ir a una página PDF | `Ctrl + G` |
| Volver / avanzar tras seguir un enlace PDF | `Alt + ←` / `Alt + →` |
| Panel lateral / miniaturas / información del PDF | `Ctrl + B` / `T` / `I` |
| Ajustar el PDF al ancho / a la página | `W` / `F` |
| Doble página / girar / modo noche del PDF | `D` / `R` / `N` |
| Resaltar, subrayar o tachar texto del PDF | `H` / `U` / `S` |
| Cambiar el color de letra del PDF | `C` |
| Deshacer un cambio del PDF | `Ctrl + Z` |
| Abrir el menú principal | `Alt` o `F10` |
| Guardar como | `Ctrl + Shift + S` |
| Retroceder / avanzar 10 segundos en vídeo | `←` / `→` |
| Vídeo anterior / siguiente | `Alt + ←` / `Alt + →` |
| Centrar y ajustar la imagen a la ventana | Doble clic sobre la imagen |
| Archivo de imagen anterior / siguiente | `←` / `→` |
| Primer / último archivo de la carpeta | `Inicio` / `Fin` |
| Navegar con la rueda | `Rueda del ratón` |
| Acercar / alejar | `Ctrl + rueda`, `+` / `-` |
| Tamaño real | `1` |
| Encajar en la ventana | `F` |
| Recortar la última selección | `Ctrl + Shift + X` |
| Copiar imagen | `Ctrl + C` |
| Deshacer / rehacer | `Ctrl + Z` / `Ctrl + Y` |
| Fotograma o página anterior / siguiente | `RePág` / `AvPág` |
| Pausar o reanudar vídeo o animación | `Espacio` |
| Retroceder o avanzar 5 segundos en un vídeo | `RePág` / `AvPág` |
| Retroceder o avanzar 1 segundo en un vídeo | `Mayús + RePág` / `Mayús + AvPág` |
| Retroceder o avanzar 10 segundos en un vídeo | `J` / `L` |
| Retroceder o avanzar un fotograma en vídeo | `,` / `.` (también `Mayús + E` / `E`) |
| Ir a un momento del vídeo | `G` |
| Repetir un tramo: inicio, final y quitar | `R` |
| Reproducir a 2× | Mantener pulsado el botón izquierdo |
| Adelantar o retrasar los subtítulos 0,1 s | `Z` / `X` |
| Acercar o alejar la imagen del vídeo | `+` / `-` |
| Activar o desactivar el minirreproductor | `I` |
| Abrir un vídeo de internet | `Ctrl + U` |
| Saltar al inicio o al 10–90 % del vídeo | `0`–`9` |
| Subir o bajar el volumen del vídeo | `↑` / `↓` |
| Silenciar o recuperar el sonido del vídeo | `M` |
| Activar o desactivar el bucle del vídeo | `B` |
| Recorrer y activar los botones del reproductor | `Tab` / `Intro` |
| Presentación | `F5` |
| Recargar imagen | `F9` |
| Captura rectangular (si esta activada) | `Win + Mayús + S` (configurable) |
| Empezar o terminar una grabación de pantalla (si esta activada) | `Win + Mayús + R` |
| Pantalla completa | `F11` |
| Salir de pantalla completa | `Esc` |
| Enviar a la Papelera | `Supr` |
| Información de la imagen | `I` |
| Usar como fondo de pantalla | `Ctrl + W` |
| Cambiar el nombre | `F2` |
| Ajustes de color | `A` |
| Copiar texto de la imagen | `O` |
| Valorar con 1–5 estrellas o quitar la valoración | `Ctrl + 1`–`5` / `Ctrl + 0` |
| Mantener, descartar o quitar la marca | `P` / `X` / `U` |
| Comparar con la siguiente imagen | `C` |
| Cambiar entre comparación en paralelo y cortina | `V` |
| Lupa | Mantener `L` |
| Doble página / lectura manga en CBZ | `D` / `M` |
| Copiar un color | `K` |
| Cuadrícula de miniaturas | `G` |
| Alternar Mosaico y Detalles en la cuadrícula | `Tab` |
| Mostrar u ocultar la tira de miniaturas | `T` |

## Instalación

KGen comprueba GitHub al abrirse y cada cinco minutos mientras permanece abierto. Con la ventana minimizada no lo comprueba: lo hace al volver a ella. Si falla la conexión, vuelve a intentarlo a los 30 segundos y dobla la espera en cada fallo, hasta cinco minutos. También puedes usar **Opciones → Buscar actualizaciones**. Cada subida a `main` publica una beta y las etiquetas `vX.Y.Z` publican versiones estables. Si hay una versión nueva, pulsa el botón de descarga. Una ventana muestra las fases **Descargando**, **Instalando** e **Iniciando** hasta que se abre la versión nueva; cerrarla con Alt+F4 durante la descarga la cancela. Mientras tanto se ocultan las demás ventanas de KGen, salvo las que tengan cambios sin guardar; al terminar se vuelven a abrir con sus archivos y, si se cancela, reaparecen. La ventana muestra la descarga y la instalación a la mitad de su velocidad real, de modo que ambas duran el doble. Después de actualizar se abre una ventana de novedades con todos los cambios desde la versión anterior, aunque se hayan saltado varias; los textos van dentro del programa y no se descargan. En la copia instalada, KGen verifica el tamaño y el SHA-256 antes de abrir el instalador. En la versión portátil, el botón abre la publicación para descargar el ZIP.

Activa **Opciones → Abrir KGen View al iniciar Windows** para abrir el visor al iniciar sesión en tu cuenta. Este ajuste es independiente de **Iniciar capturas con Windows**.

El instalador abre un asistente en el que puedes elegir la carpeta y añadir `kgen-cli` al PATH. Contiene todos los archivos, así que no necesita conexión. Con **Configurar y abrir KGen View** marcado en la última página, el programa instalado da la bienvenida a Karmancos y permite elegir la configuración inicial:

- **Activar capturas de pantalla** (`Win + Mayús + S`) y **Activar grabaciones** (`Win + Mayús + R`). Lo que actives también se inicia con Windows.
- **Iniciar con Windows** abre el visor al iniciar sesión.
- **Acceso directo en el escritorio**.
- **Barra de música**, desmarcada la primera vez.
- **Mantener el tamaño de la ventana**, también desmarcada la primera vez. La ventana no se ajusta a cada imagen y conserva su tamaño y su posición.

Si ya usabas KGen View, las opciones aparecen como las tengas configuradas. El asistente pide cerrar las ventanas abiertas de KGen antes de instalar.

**Empezar** guarda la elección y abre KGen View. Cerrar la ventana en ese paso con Alt+F4 deja el programa instalado sin activar ninguna opción.

El instalador `KGenView-Setup-x64.exe` instala la aplicación en el perfil del usuario sin permisos de administrador y la ofrece en **Abrir con** para imágenes, ZIP, CBZ y formatos de vídeo como MP4, MKV, WebM, MOV y AVI.

El Explorador usa los iconos de KGen View cuando la aplicación está seleccionada como predeterminada para esa extensión. Al actualizar, Windows conserva las asociaciones anteriores. Si una extensión sigue mostrando el icono de su grupo, vuelve a seleccionar KGen View para esa extensión en **Configuración → Aplicaciones → Aplicaciones predeterminadas**.

Si estás usando una compilación local, el script de release genera estos archivos en `dist\`:

```text
dist\KGenView.exe
dist\kgen-cli.exe
dist\KGenView-Portable-x64.zip
dist\KGenView-Setup-x64.exe
```

Para usar la aplicación sin instalarla, extrae `KGenView-Portable-x64.zip` y abre `KGenView.exe` con las carpetas `vlc` y `pdfium` a su lado. `kgen-cli.exe` también necesita `KGenView.exe` en su misma carpeta. El ejecutable suelto sigue disponible para abrir imágenes; la lectura PDF requiere la carpeta `pdfium`.

## Compilación desde el código fuente

### Requisitos

- Windows 10 u 11 de 64 bits.
- Rust estable con el target MSVC de 64 bits.
- Visual Studio Build Tools con las herramientas de C++ y el Windows SDK.
- Inno Setup 6 para generar el instalador.

La compilación de desarrollo solo necesita Rust y las herramientas de compilación de Windows. Inno Setup es necesario únicamente para crear el instalador.

Para probar la apertura de PDF en desarrollo, ejecuta `.\scripts\prepare-pdf-runtime.ps1`. El ejecutable de Cargo detecta el runtime verificado en `target\pdfium-deps\pdfium`.

### Ejecutar en desarrollo

```powershell
cargo run --release -- "C:\ruta\a\una\imagen.png"
```

Sin una ruta inicial, la aplicación se abre vacía y puedes cargar una imagen mediante el menú o arrastrándola a la ventana.

### Crear una release

GitHub Actions compila cada push a `main` y publica una beta. Para publicar una versión estable, actualiza `version` en `Cargo.toml` y `Cargo.lock`, escribe las notas en `docs/releases/vX.Y.Z.md`, crea la etiqueta correspondiente (`vX.Y.Z`) y súbela a GitHub. La etiqueta debe coincidir con la versión del proyecto; la publicación incluye el instalador, el ejecutable portable y los hashes SHA-256.

```powershell
.\scripts\build-release.ps1
```

El script ejecuta el formateador, Clippy y las pruebas antes de compilar la versión optimizada. Después copia el ejecutable a `dist\` y compila el instalador con Inno Setup.

Para firmar los artefactos de forma opcional, define estas variables de entorno antes de ejecutar el script:

```powershell
$env:KGEN_SIGN_CERT = "C:\ruta\certificado.pfx"
$env:KGEN_SIGN_PASSWORD = "tu-contraseña"
.\scripts\build-release.ps1
```

La firma requiere `signtool.exe`, incluido en el Windows SDK.

## Privacidad y red

KGen View no recopila telemetría. Al iniciar, las copias instaladas consultan las versiones publicadas en GitHub mediante HTTPS. Antes de instalar una actualización, el visor verifica el tamaño y el SHA-256 de la descarga y pide guardar los cambios pendientes. El instalador espera a que se cierre el proceso y, al terminar, reabre el archivo activo o el miembro del ZIP/CBZ. El Administrador de reinicio de Windows coordina las otras ventanas abiertas. Como todavía no hay un certificado Authenticode, el hash comprueba la integridad respecto al manifiesto publicado, pero no autentica por separado al editor. Los enlaces de imagen y catálogo se descargan mediante HTTPS en segundo plano. KGen limita cada respuesta de imagen a 128 MiB y cada página JSON a 4 MiB.

Usa **Archivo > Abrir enlace o catálogo** para abrir una URL que hayas copiado al portapapeles. También puedes configurar un enlace API de catálogo y una clave de lectura desde **Información**; ese panel se puede abrir aunque todavía no haya una imagen cargada. KGen entiende catálogos JSON que devuelvan imágenes en `items`, `images`, `files` o `results`, con enlaces absolutos o relativos y paginación opcional. En la API Java de Karmancos, configura la URL de un catálogo concreto, con la forma `https://dominio/api/v1/kgen/catalogs/slug`. Para catálogos grandes, las imágenes se descargan al navegar, no todas al abrir el catálogo. KGen limita la caché de cada catálogo a 512 MiB y la lectura del catálogo a dos minutos. Las credenciales solo se envían a enlaces del mismo origen que el enlace API configurado.

El instalador de Windows registra el protocolo `kgen-view://`. La web de Karmancos puede
usarlo para abrir directamente el catálogo remoto en KGen. Las copias portables no
registran protocolos de Windows automáticamente; para abrir un catálogo desde una copia
portable, copia el enlace API y usa **Archivo > Abrir enlace o catálogo**.

La clave de lectura se guarda por usuario en el Registro de Windows, bajo:

```text
HKEY_CURRENT_USER\Software\KGenView
```

Si no abres enlaces remotos, KGen View sigue funcionando sin conexión.

## Uso con IA mediante MCP

KGen View incluye un servidor [MCP](https://modelcontextprotocol.io/) local por **stdio** con 47 herramientas. Un asistente compatible puede usar los modelos de IA, editar imágenes, trabajar con PDF y crear documentos sin abrir ninguna ventana. También puede controlar el visor. No abre puertos y solo funciona mientras el asistente lo tiene en marcha.

En Claude Code:

```powershell
claude mcp add --scope user kgen-view -- "$env:LOCALAPPDATA\Programs\KGenView\KGenView.exe" --mcp
```

En otros clientes que usan `mcpServers`:

```json
{
  "mcpServers": {
    "kgen-view": {
      "command": "C:\\ruta\\a\\KGenView.exe",
      "args": ["--mcp"]
    }
  }
}
```

`kgen-cli connect` muestra las dos opciones con la ruta de tu instalación.

### Herramientas

| Grupo | Qué puede hacer |
| --- | --- |
| Creación de PDF | `pdf_create`, `pdf_from_images` y la guía de diseño `pdf_guide` |
| PDF existentes | Leer texto, buscar, exportar páginas, unir, dividir, reordenar, girar, numerar, poner marcas de agua, rellenar formularios, resaltar, subrayar, tachar, cambiar el color de las letras (`pdf_color`), poner logos o firmas (`pdf_add_image`) y extraer fotos |
| Imágenes | Ver, comparar, convertir, editar por pasos, leer texto y hacer hojas de contactos |
| Modelos de IA | Ver los modelos, instalarlos y ampliar imágenes con la tarjeta gráfica |
| Archivos | Listar carpetas, buscar duplicados, leer y cambiar estrellas y etiquetas, abrir ZIP y CBZ, y capturar la pantalla |
| Visor | Abrir, navegar, editar, guardar, organizar, comparar, presentar, leer PDF, reproducir vídeo, cambiar ajustes, controlar la ventana y enviar teclas o clics |

### Documentos PDF

La creación de PDF es exclusiva del asistente: no está en el visor ni en la consola. El asistente describe el contenido y KGen View compone el documento con su propio motor, sin programas externos ni conexión.

- Fotos en cualquier formato que abra el visor, a sangre, a página completa, con texto alrededor, en galerías, con filtros y con marcas numeradas. Se recortan sin deformarse y se avisa si no tienen bastante resolución.
- Ocho temas, seis tipos de portada, índice, encabezados, pies, notas y varias columnas.
- Tablas, gráficos vectoriales, fórmulas, código con colores, códigos QR, facturas, certificados, currículos y diapositivas.
- División de palabras en seis idiomas, fuentes incrustadas, marcadores, enlaces y etiquetas de accesibilidad.
- Archivo en PDF/A y PDF/UA si se pide. La conformidad la comprueba el propio generador, no un validador externo.
- El asistente recibe una vista previa de las páginas para corregirlas antes de entregar el documento.

### Permisos

Las herramientas crean archivos nuevos y solo reemplazan otros con `overwrite`. Las que cambian archivos lo declaran en el protocolo para que el cliente pueda pedir permiso. Abrir otro archivo con cambios sin guardar da un error, y las confirmaciones de borrado las respondes tú en la ventana.

Un asistente conectado puede leer los archivos locales que le indiques y recibe el contenido de lo que consulta, incluidas las capturas. Conecta solo clientes de confianza.

## Consola

`kgen-cli.exe` ofrece la caja de herramientas sin abrir ventanas, salvo `update-demo`, `install-demo` y `whats-new`. El instalador puede añadirla al PATH con la casilla **Poder usar kgen-cli desde cualquier carpeta**.

```powershell
kgen-cli
kgen-cli help image edit
kgen-cli image convert *.png --format jpg --quality 85 --output-folder web
kgen-cli image upscale foto.jpg --model KGen-Photo_x4
kgen-cli image edit foto.jpg --operations "op=resize width=1600" --suffix=-web
kgen-cli image ocr recibo.png
kgen-cli pdf merge portada.pdf informe.pdf --output completo.pdf
kgen-cli pdf fill formulario.pdf relleno.pdf "nombre=Ana López" acepto=true
kgen-cli update-demo
kgen-cli install-demo
kgen-cli whats-new
```

`update-demo` muestra la ventana de actualización sin descargar ni instalar nada. Cada fase dura 5 segundos; `kgen-cli update-demo 10` la alarga a 10. `install-demo` muestra la bienvenida y la configuración inicial sin guardar nada. `whats-new` abre la ventana de novedades con el último cambio; `kgen-cli whats-new 5` muestra los cinco últimos.

`--json` devuelve el resultado en JSON para usarlo en scripts. El código de salida es 0 si todo va bien, 1 si falla la operación y 2 si la orden no es correcta. La ayuda está en inglés.

## Arquitectura y rendimiento

KGen View mantiene una interfaz Win32 y renderizado Direct2D. La ventana coordina servicios de carga, catálogo, vigilancia de carpetas y operaciones de archivo; sus implementaciones son módulos Rust con visibilidad explícita.

- **Carga progresiva:** abre una vista ajustada y solicita detalle de la región visible al ampliar. JPEG aprovecha la reducción nativa de WIC cuando está disponible. Las dimensiones mostradas siguen siendo las originales.
- **Páginas bajo demanda:** TIFF carga una página cada vez. GIF conserva el estado de composición y una caché limitada de fotogramas, sin expandir toda la animación en RAM.
- **Edición geométrica:** rotación, volteo y recorte se almacenan como operaciones; deshacer/rehacer conserva instrucciones en lugar de copias completas. Guardar y convertir usan la resolución original.
- **Trabajo en segundo plano:** carga, precarga, catálogo, guardado, preparación del portapapeles, renombrado, Papelera y limpieza de ZIP. Los resultados tienen propiedad explícita en buzones acotados.
- **Renderizado:** texturas divididas en bloques y reutilizadas entre fotogramas compatibles; el repintado se produce por eventos. Minimizar pausa animación, presentación y precarga y libera cachés de presentación.
- **Carpetas:** listas compartidas con búsqueda indexada y notificaciones de cambios; la comprobación periódica queda como alternativa cuando Windows no permite vigilar la carpeta.
- **ZIP/CBZ:** navegación ligada al índice ordenado del archivo, lectores reutilizados por trabajador, extracción bajo demanda y temporales con vida útil ligada al visor o a una exportación.

El presupuesto por proceso permite reservar hasta **512 MiB de buffers CPU controlados** y **64 MiB de texturas de imagen**. La vista previa se limita a 32 MiB, la precarga a 16 MiB y la caché de fotogramas GIF a 32 MiB, subordinadas al presupuesto CPU común. Los códecs, Direct2D y sus controladores pueden realizar asignaciones internas adicionales: estos valores no son un límite absoluto de memoria del proceso.

Se conservan los límites de dimensiones de 100.000 × 100.000 píxeles, 512 páginas/fotogramas y 64 MiB de entrada SVG. La exportación devuelve un error cuando no puede conservar la resolución original dentro de los límites; no reduce silenciosamente el archivo guardado. JPEG XL usa hasta dos hilos de decodificación.

Consulta [docs/performance.md](docs/performance.md) para reproducir mediciones, revisar las decisiones de arquitectura y ejecutar las comprobaciones de calidad.

## Comunidad y contribuciones

Consulta el [código de conducta](CODE_OF_CONDUCT.md), la [guía para contribuir](CONTRIBUTING.md), la [política de seguridad](SECURITY.md) y la [declaración de accesibilidad](ACCESSIBILITY.md) antes de participar o informar de un problema.

## Licencia

KGen View se distribuye bajo la licencia MIT. Consulta [LICENSE](LICENSE) para ver el texto completo.

## Reescalado opcional con KGen ESGAN

En **Redimensionar imagen**, elige **Local** para ajustar manualmente las dimensiones sin descargas. Para ampliar con IA, elige un modelo y después **2×** o **4×**. Cada perfil indica su especialidad y su escala nativa. Los perfiles opcionales **Photo Clean Edge** y **Anime Clean Edge** se ajustaron para limpiar ruido, desenfoque y JPEG en fotografía o anime; las variantes compactas siguen disponibles cuando importa más la velocidad. RealESRGAN Plus selecciona los pesos correspondientes al factor elegido. Si la escala nativa de otra red es distinta, el motor ajusta el resultado. La salida admite hasta 32 megapíxeles.

**Generar** guarda un PNG junto al archivo local y abre la copia. Por ejemplo, al ampliar foto.jpg dos veces con Portrait a 4× se crean foto_Portrait_4x_001.png y foto_Portrait_4x_002.png. No se sobrescribe el original. Guarda primero las imágenes sin ruta propia en una carpeta con permiso de escritura. El modo local conserva el flujo de edición manual.

### Instalación y actualizaciones

Al instalar un perfil se descargan desde [GitHub](https://github.com/Spinnin34/KGen-ESGAN) el motor, DirectML y los pesos elegidos. El botón **Descargar todos los modelos** instala los 17 archivos FP16 y el motor compartido (unos 207 MB en total). También se puede instalar un perfil a la vez; KGen ESGAN no es obligatorio y el modo local sigue funcionando sin conexión. Cuando están disponibles todos los archivos de la versión aprobada, desaparece la fila de descargas. El visor funciona sin conexión con los perfiles instalados.

El catálogo de cada versión del visor incluye las huellas SHA-256. Si se requiere otra versión aparece **Actualizar**. La verificación se realiza antes del uso y una copia dañada se descarga de nuevo. Para desinstalar cierra el visor y elimina la versión correspondiente de %LOCALAPPDATA%\KGenESGAN. El instalador independiente comparte esta ubicación.

Durante el procesamiento se conserva la imagen de fondo con una onda diagonal y un GIF animado. La capa se desvanece al finalizar.
### Perfiles de detalle 0.1.2

Portrait, Photo y Anime Refined combinan la red específica con SPAN y un realce limitado de luminancia. Prueba primero sin marcar la nitidez adicional. La mejora de textura aumenta el tiempo de proceso y puede acentuar ruido. [Ver mediciones y condiciones](https://github.com/Spinnin34/KGen-ESGAN/blob/main/benchmarks/DETAIL.md). El visor puede reutilizar archivos de la versión 0.1.0 si coinciden tamaño y SHA-256. Conserva esa carpeta para seguir usando los componentes compartidos sin conexión.
