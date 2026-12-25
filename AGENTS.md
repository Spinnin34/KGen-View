# Instrucciones del proyecto KGen View

## Publicación y actualizaciones

- Mantén operativo el publicador de `.github/workflows/windows.yml`: cada push a `main` pasa los controles de calidad, compila Windows y publica una beta en GitHub Releases. Las instalaciones siguen la beta más reciente y muestran el botón de actualización cuando hay una versión nueva.
- Las versiones estables se publican al subir una etiqueta `vX.Y.Z` que coincida exactamente con `version` en `Cargo.toml`. No cambies la versión para publicar betas. Sus notas se escriben en `docs/releases/vX.Y.Z.md`; si falta el archivo, se listan los commits.
- Publica las actualizaciones beta y estables sin emojis en el título, los encabezados ni el contenido de las notas de GitHub Releases. Escribe también sin emojis el texto de los commits que alimenta esas notas.
- Cuando el usuario pida actualizar o corregir la app, conserva el flujo completo de actualización. Tras implementar y validar los cambios, publícalos en `main` y comprueba que Actions haya completado la compilación y la publicación, salvo que el usuario pida expresamente no publicar.
- Antes de publicar, conserva cambios locales previos y revisa el conjunto de archivos que se va a incluir. No añadas `.idea/`, secretos ni ejecutables locales de `dist/`; Actions genera los instaladores y manifiestos de release.
- Para validar localmente, ejecuta `cargo fmt -- --check` y `cargo check --locked`. La validación de GitHub Actions también ejecuta Clippy, tests y una compilación optimizada; no omitas ese workflow al publicar.

## Integridad del actualizador

- Conserva `schema_version: 1` del manifiesto, el repositorio `Spinnin34/KGen-View`, las URLs HTTPS de GitHub permitidas y la verificación SHA-256 del instalador antes de ejecutarlo.
- Mantén el actualizador fuera del hilo de interfaz, limita tamaños y tiempos de descarga y no ejecutes una descarga cuya huella o tamaño no coincidan.
- Conserva las imágenes abiertas al actualizar: cada proceso/ventana registra su archivo actual con `RegisterApplicationRestart`, y las selecciones de ZIP deben restaurar archivo y miembro. Al cambiar la carga, navegación o ruta guardada, actualiza también los argumentos de reinicio.
- La publicación actual no tiene firma Authenticode: HTTPS y SHA-256 detectan corrupción, pero no autentican al publicador de forma independiente. No afirmes lo contrario.
- Las copias portables no reciben instalación automática; documenta cualquier cambio de este comportamiento.

## Desarrollo profesional en Rust

- Antes de cambiar código, inspecciona el árbol, Cargo.toml, Cargo.lock, configuración de CI, convenciones locales y el flujo funcional afectado. Entiende el propósito de la implementación existente.
- Prioriza Rust estable y compatible con la edición, MSRV, dependencias y plataformas que declara el proyecto. No cambies la edición o MSRV incidentalmente.
- Escribe código limpio, modular, idiomático y mantenible. Evita duplicación, abstracciones especulativas, clones innecesarios y dependencias nuevas sin una necesidad demostrable.
- No uses unwrap() ni expect() en rutas normales de producción salvo que una invariancia comprobada lo justifique y quede documentada. Modela y propaga errores con contexto útil; no ocultes fallos.
- No dejes código incompleto, TODO ni implementaciones ficticias sin justificarlo claramente en el resultado.
- Para funcionalidades importantes y correcciones de regresiones, añade o actualiza pruebas apropiadas según la arquitectura existente. No cambies el alcance del producto con pruebas, dependencias o infraestructura innecesarias.
- Usa Rustfmt y Clippy cuando estén disponibles y los comandos sean pertinentes. Ejecuta cargo check y las pruebas pertinentes para el cambio. Respeta Cargo.lock y usa --locked en validaciones reproducibles cuando corresponda.
- Revisa seguridad, concurrencia y rendimiento según el riesgo real del cambio; mide antes de optimizar.
- Antes de agregar una dependencia o utilizar una API cuyo comportamiento no esté claro, comprueba el manifiesto, la versión resuelta y la documentación oficial de Rust o del proyecto upstream. No instales herramientas automáticamente.
- Selecciona solo la Skill Rust pertinente para la tarea y añade otras como apoyo cuando el trabajo realmente cruce esas áreas. No actives las doce Skills para tareas sencillas.
- Antes de finalizar, revisa el diff completo, comprueba que los cambios respetan las funcionalidades existentes y ejecuta las verificaciones relevantes. Informa los comandos ejecutados, los resultados y cualquier limitación o problema pendiente.
