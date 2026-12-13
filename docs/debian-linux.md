# KGen View en Debian

La versión Linux es una beta nativa para Ubuntu 22.04 y 24.04 y Debian 12 en `amd64`.
El mismo paquete sirve para Ubuntu y Debian. Antes de adjuntarlo, GitHub Actions
lo instala en entornos limpios y abre un PNG, un PDF y un CBZ en X11 virtual.
GitHub Actions crea el paquete `KGenView-Debian-amd64.deb` al publicar una beta
o una versión estable. Descárgalo desde los recursos de la versión en GitHub
Releases e instálalo con:

```sh
sudo apt install ./KGenView-Debian-amd64.deb
```

También puedes iniciar el visor desde el menú de aplicaciones o desde una
terminal:

```sh
kgen-view /ruta/a/imagen.png
```

El paquete incluye PDFium y sus avisos de licencia. APT instala las bibliotecas
de escritorio necesarias. Para reproducir vídeo, KGen View abre el reproductor
mpv en una ventana aparte. APT lo instala junto con el visor.

## Funciones disponibles

- Captura permite seleccionar una región sin puntero en X11 y guarda el PNG en
  Imágenes/KGen. En Wayland usa el portal de captura del escritorio, que
  controla la selección, el puntero y la ubicación del archivo.
- Papelera o Supr pide confirmación antes de mover una imagen local a la
  papelera del escritorio. No elimina miembros de ZIP o CBZ.

- Abre imágenes raster, SVG, AVIF, DDS y JPEG XL, entre otros formatos.
- Recorre imágenes de una carpeta o miembros de archivos ZIP y CBZ. Los GIF se
  reproducen dentro del visor.
- Recorta, gira, voltea, cambia el tamaño de imagen y ajusta el lienzo con
  anclaje y fondo transparente o de color. Deshacer y Rehacer mantienen el
  historial de edición. Exporta el resultado a un formato de imagen disponible.
- Lee PDF con navegación por páginas, zoom y búsqueda de texto.
- Incluye zoom, vista de información, pantalla completa, presentación y apertura
  mediante arrastrar y soltar. Arrastra la imagen o el PDF ampliado para
  desplazarte. Pulsa F para volver a ver el contenido completo.
  Si cambias de archivo o cierras con ediciones pendientes, puedes volver a
  la imagen para guardarla o descartar los cambios.

Atajos principales: `Ctrl+O` abre, `Ctrl+Mayús+S` guarda como, `Ctrl+Z` deshace,
`Ctrl+Y` rehace, las flechas recorren imágenes o páginas, `F` ajusta la imagen,
`F11` alterna pantalla completa e `I` muestra información.

## Diferencias con Windows

Este port todavía no ofrece todas las funciones de Windows. La reproducción de
vídeo se delega a mpv y aún faltan el reproductor integrado,
anotación de pantalla, servidor MCP, actualización automática,
ampliación ESRGAN y varias herramientas avanzadas de PDF y preferencias.

Las actualizaciones Linux se instalan descargando el `.deb` más reciente y
volviendo a ejecutar `sudo apt install ./KGenView-Debian-amd64.deb`. El
actualizador automático existente sigue perteneciendo a la versión Windows.
