# Live Remote

App nativa de Android (Kotlin + Jetpack Compose) para controlar desde el móvil el estudio de streaming Live, cuya versión de Windows está en la rama `main`.

## Qué hace

- Cambiar de escena.
- Silenciar canales de audio (tocar) y ajustar su volumen (mantener pulsado).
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

Necesita el JDK 17 (`JAVA_HOME`) y el SDK de Android 35 (`ANDROID_HOME` o `sdk.dir` en `local.properties`).

```powershell
.\gradlew.bat assembleDebug testDebugUnitTest
```

El APK queda en `app/build/outputs/apk/debug/app-debug.apk`.
