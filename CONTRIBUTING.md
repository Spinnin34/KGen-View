# Contribuir a KGen View

Se aceptan informes reproducibles, propuestas, documentación y cambios de código. Para cambios grandes, abre primero un issue y describe el problema que quieres resolver.

## Antes de enviar cambios

- Busca issues existentes y comprueba que la propuesta encaja con una aplicación nativa para Windows.
- Mantén cada pull request centrado en un cambio y explica cómo reproducir o revisar el resultado.
- No incluyas `.idea/`, secretos, credenciales ni ejecutables locales de `dist/`. GitHub Actions genera los instaladores, ZIP portátiles y manifiestos de release.
- No publiques claves ni enlaces privados en issues, commits, capturas o logs.

## Preparar y validar el código

Usa Rust estable y las herramientas de compilación de Windows. Antes de abrir un pull request, ejecuta:

```powershell
cargo fmt -- --check
cargo check --locked
```

GitHub Actions ejecuta además Clippy, las pruebas y una compilación optimizada para Windows. Si el cambio necesita comprobaciones manuales, descríbelas en el pull request y anota el resultado. Para cambios visuales, añade capturas sin información privada.

## Cambios del actualizador y publicaciones

Los cambios del actualizador deben conservar la verificación SHA-256, los límites de descarga, las URL HTTPS permitidas y la restauración de la imagen abierta. La publicación no tiene firma Authenticode; no describas SHA-256 como autenticación del publicador.

Cada push a `main` publica una beta automáticamente. No cambies `version` en `Cargo.toml` para una beta. Una versión estable usa una etiqueta `vX.Y.Z` que coincida exactamente con `version` y toma sus notas de `docs/releases/vX.Y.Z.md`. Los mensajes de commit alimentan las notas de release: escríbelos sin emojis y sin incluir secretos.

Para explicar un cambio en las notas de publicación, agrupa las mejoras en el cuerpo del commit. Escribe el título de cada cambio en una línea y sangra las explicaciones con dos espacios. Por ejemplo,

```markdown
### Reproductor de vídeo

- **Miniatura estable al arrastrar** (`video_preview.rs`)
  - La miniatura conserva el último fotograma mientras llega el siguiente. El tiempo sigue al puntero.
```

El generador reúne los apartados, numera los cambios y añade el resultado de las pruebas de Actions. Si el commit solo tiene asunto, lo incluye en «Mejoras y correcciones».

## Pull requests

Usa la plantilla del repositorio. Describe el problema, el cambio, las comprobaciones realizadas y cualquier efecto visible para las personas usuarias. Mantén la documentación al día cuando cambien el comportamiento, los atajos o el proceso de instalación.
