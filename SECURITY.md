# Política de seguridad

## Versiones

Indica la versión o etiqueta de KGen View afectada y si usas la instalación o la copia portable. Las publicaciones actuales se pueden consultar en [GitHub Releases](https://github.com/Spinnin34/KGen-View/releases). No se garantiza una corrección para versiones antiguas.

## Informar de una vulnerabilidad

No publiques vulnerabilidades, pasos de explotación, archivos de prueba, credenciales ni datos personales en un issue o pull request público.

1. Si está disponible, utiliza **Security → Report a vulnerability** en el repositorio para enviar un informe privado.
2. Si esa opción no aparece, contacta en privado con las personas mantenedoras mediante los canales publicados en [el perfil de GitHub del proyecto](https://github.com/Spinnin34). Si no encuentras un canal privado, abre un issue solicitando una forma privada de contacto, sin describir la vulnerabilidad.

Incluye la versión afectada, versión de Windows, impacto, pasos mínimos para reproducir el problema y cualquier mitigación conocida. Comparte únicamente la información necesaria y elimina claves, tokens y datos de terceros.

No hay un plazo de respuesta garantizado. El equipo confirmará la recepción y coordinará la divulgación cuando pueda hacerlo de forma segura.

## Actualizaciones

KGen descarga actualizaciones mediante HTTPS y verifica el tamaño y el SHA-256 frente al manifiesto. La publicación actual no tiene firma Authenticode: SHA-256 detecta corrupción, pero no autentica por separado al publicador.
