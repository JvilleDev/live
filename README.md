# Live Remote

App nativa de Android (Kotlin + Jetpack Compose) para controlar desde el móvil el estudio de streaming Live, cuya versión de Windows está en la rama `main`.

## Qué hace

- Cambiar de escena, con los grupos de escenas del PC (tocar el nombre de un grupo lo pliega solo en el móvil).
- Silenciar canales de audio (tocar) y ajustar su volumen (mantener pulsado).
- Iniciar y parar el directo (con confirmación) y la grabación.
- Ver el estado del directo y de cada destino.
- Escenas, fuentes y audio (con faders) en pestañas; modo estudio si Live lo ofrece.
- Previa del programa, estadísticas del PC y del directo, y chat de Twitch, por WebSocket.
- Escribir en el chat desde el móvil y, tocando un mensaje, responder, borrarlo, expulsar temporalmente, banear, advertir, dar o quitar moderador y VIP, o hacer shoutout.
- Moderar el chat entero: modo lento, solo seguidores, solo suscriptores, solo emotes, mensajes únicos, Shield Mode, vaciar el chat y levantar baneos. Lo del chat entero requiere una versión de Live que lo ofrezca. Requiere una versión de Live que ofrezca `/ws`.
- (Solo variante `github`) Avisar al abrir la app de un release nuevo en GitHub, descargarlo e instalarlo si lo confirmas.

## Conexión por la red local

Requiere Live con el acceso por red activado (*Settings → General → Remote control → Allow on this network*).

1. Móvil y PC en la misma red; abre la app y toca tu PC.
2. Comprueba que el código del móvil coincide con el del PC y acepta en el PC.

La conexión va cifrada y el móvil recuerda el certificado del PC.

## Conexión por cable USB

1. Activa la depuración USB, conecta el móvil y ejecuta `adb reverse tcp:47800 tcp:47800`.
2. En la app, elige *Use a USB cable instead* e introduce el token del archivo `mcp.json` de Live.

Para iniciar el directo desde la app hay que activar en Live *Stream > Allow agent to go live*.

## Compilar

Necesita el JDK 17 (`JAVA_HOME`) y el SDK de Android 35 (`ANDROID_HOME` o `sdk.dir` en `local.properties`).

```powershell
.\gradlew.bat assembleGithubDebug testGithubDebugUnitTest testPlayDebugUnitTest
```

Hay dos variantes: `github` (APK en `app/build/outputs/apk/github/debug/app-github-debug.apk`, se actualiza desde los releases de GitHub) y `play` (sin actualizador propio, como exige Google Play). Publicar en Play: [docs/play/listing.md](docs/play/listing.md).
