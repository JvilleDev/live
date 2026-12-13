# Live Remote

App nativa de Android (Kotlin + Jetpack Compose) para controlar desde el móvil el estudio de streaming Live, cuya versión de Windows está en la rama `main`.

## Qué hace

- Cambiar de escena.
- Silenciar canales de audio y ajustar su volumen.
- Iniciar y parar el directo (con confirmación) y la grabación.
- Ver el estado del directo y de cada destino.

## Conexión

Por ahora funciona **solo por cable USB**: el servidor de Live escucha únicamente en el propio PC.

1. Abre Live en el PC.
2. Activa la depuración USB en el móvil, conéctalo y ejecuta `adb reverse tcp:47800 tcp:47800`.
3. En la app, introduce el token que aparece en el archivo `mcp.json` de la configuración de Live.

Para iniciar el directo desde la app hay que activar en Live *Stream > Allow agent to go live*.

El control por Wi-Fi requiere cambios en la app de Windows (rama `main`) y todavía no está hecho.

## Compilar

Abre la carpeta en Android Studio, que descarga Gradle y el SDK necesarios. El proyecto aún no incluye `gradlew`; se genera con `gradle wrapper`.
