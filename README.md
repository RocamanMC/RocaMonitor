<div align="center">
  <img src="assets/icon-256.png" alt="RocaMonitor Logo" width="110" />
  <h1>RocaMonitor</h1>
  <p>
    <strong>Monitor de sistema ultracompacto y nativo en Rust para la bandeja de Windows (System Tray)</strong>
  </p>
  <p>
    <img src="https://img.shields.io/badge/Rust-2024-orange?logo=rust" alt="Rust" />
    <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11-0078D6?logo=windows" alt="Windows 10/11" />
    <img src="https://img.shields.io/badge/RAM-~5%20MB-22C55E" alt="Consumo RAM" />
    <img src="https://img.shields.io/badge/Portable-Single%20.exe-38BDF8" alt="Portable" />
  </p>
  <br />
  <p>
    <a href="https://github.com/RocamanMC/RocaMonitor/releases/latest/download/roca-monitor.exe">
      <img src="https://img.shields.io/badge/%E2%AC%87%EF%B8%8F%20DESCARGAR%20ROCA--MONITOR.EXE-Windows%20Portable-22C55E?style=for-the-badge&logo=windows" alt="Descargar roca-monitor.exe" height="44" />
    </a>
  </p>
  <p>
    <sub>Descarga directa (un solo clic, sin instalador) · <a href="https://github.com/RocamanMC/RocaMonitor/releases/latest">Ver notas de la versión</a></sub>
  </p>
</div>

---

**RocaMonitor** es una utilidad nativa para Windows escrita en **Rust** usando directamente la API Win32 (`windows-sys`), diseñada para vigilar el uso de **CPU**, **RAM** y **Red** en tiempo real desde la bandeja del sistema con un consumo prácticamente nulo.

## ✨ Características principales

- **⚡ Consumo mínimo real**: alrededor de **~5 MB** de RAM privada en reposo y **~0% de CPU**. Las ventanas se crean bajo demanda y se destruyen por completo al cerrarse para liberar memoria GDI/DWM al instante.
- **🎯 Porcentaje real de CPU**: usa el contador oficial `\Processor Information(_Total)\% Processor Utility` (PDH), el mismo que muestra el **Administrador de tareas** de Windows 10/11 (con respaldo automático a `GetSystemTimes`).
- **🎨 Iconos dinámicos en la bandeja**:
  - **Modo 2 iconos** *(CPU + RAM)* con barra superior identificativa (**cian** = CPU, **violeta** = RAM) y estilos **Pixel** o **Barra**.
  - **Modo 1 icono combinado** con dos barras verticales limpias (CPU a la izquierda, RAM a la derecha).
  - **Color dinámico según carga**: verde (`< 60%`), ámbar/naranja (`60% – 84%`) y rojo (`>= 85%`).
- **🔍 Culpable al instante en el tooltip**: en reposo no escanea procesos (ahorra recursos); cuando CPU o RAM suben a naranja o rojo (`>= 60%`), muestra automáticamente qué proceso está consumiendo más y cuánto.
- **📊 Panel rápido flotante (Dashboard)**: gráficas *Sparkline* en vivo de CPU y RAM, velocidad de red (`↓ / ↑`), **Top 3 procesos por RAM** y accesos directos a `taskmgr.exe`, `resmon.exe` y copiar resumen.
- **🖌️ Ventana de Configuración moderna con 4 temas**: *Oscuro Slate*, *Noche Púrpura*, *Esmeralda* y *Claro*, con persistencia automática en el Registro (`HKCU\Software\RocaMonitor`).
- **🔔 Alertas configurables**: notificación opcional cuando CPU o RAM superan de forma sostenida el umbral elegido (`70%`, `80%` o `90%`).
- **📦 100% Portable + Instalación en 1 clic**: un único `.exe` sin dependencias externas. Incluye botón **Instalar** para copiarlo a `%LocalAppData%\RocaMonitor\roca-monitor.exe` y opción de **Iniciar con Windows**.

---

## 🖱️ Controles rápidos

| Acción sobre el icono | Resultado |
| :--- | :--- |
| **Clic izquierdo** | Abre el Administrador de tareas (`taskmgr.exe`) |
| **Clic central** | Abre / cierra el **Panel rápido (Dashboard)** |
| **Clic derecho** | Menú contextual (*Configuración*, *Panel rápido*, *Modo/Estilo*, *Monitor de recursos*, *Copiar resumen*, *Iniciar con Windows*, *Salir*) |
| **Pasar el ratón** | Tooltip con CPU %, RAM % (GB), Red `↓ / ↑` y proceso principal si hay carga alta |

---

## 🛠️ Compilar desde el código fuente

### Requisitos
- [Rust](https://www.rust-lang.org/tools/install) (edición 2024) en Windows 10/11.

### Compilación en Release
```powershell
git clone https://github.com/RocamanMC/RocaMonitor.git
cd RocaMonitor
cargo build --release
```

El ejecutable optimizado se generará en:
```text
target\release\roca-monitor.exe
```

---

## 📁 Estructura del proyecto

```text
RocaMonitor/
├── assets/
│   ├── icon-256.png          # Logo de la aplicación
│   └── roca-monitor.ico      # Icono multi-resolución incrustado en el .exe
├── src/
│   ├── main.rs               # Bucle Win32, instancia única (Mutex) y temporizador
│   ├── config.rs             # Persistencia en Registro y paletas de temas
│   ├── metrics.rs            # CPU (PDH), RAM, Red (GetIfTable) y muestreo de procesos
│   ├── icon.rs               # Renderizado pixel-art de iconos dinámicos en el tray
│   ├── tray.rs               # Gestión de iconos, tooltips, alertas y menú contextual
│   ├── ui_draw.rs            # Primitivas de dibujo modernas con doble buffer y DWM
│   ├── settings_ui.rs        # Ventana de Configuración visual
│   └── dashboard_ui.rs       # Panel rápido flotante con gráficas Sparkline
├── build.rs                  # Incrustación de icono y metadatos en el binario
└── Cargo.toml                # Dependencias y perfil release optimizado por tamaño
```

---

<div align="center">
  Desarrollado por <a href="https://rocaman.vercel.app/">Rocaman</a>
</div>
