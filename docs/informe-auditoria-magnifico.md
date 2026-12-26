# Magnífico 1.0.7 · Auditoría de funcionamiento y rendimiento

**26 de diciembre de 2026** · Informe técnico del proyecto

## Estado de la implementación

La revisión posterior incorporó cambios para F01–F16 y R01–R04. Las secciones de auditoría que siguen describen la situación inicial. La [verificación posterior](#6-verificación-posterior) recoge las pruebas actuales, los cambios de comportamiento y los límites de la validación.

## Resumen ejecutivo

La prioridad es **evitar que una eliminación alcance datos que cambiaron después del escaneo**. En pruebas con archivos temporales, el analizador eliminó un archivo nuevo dentro de una carpeta seleccionada y otro archivo que se había modificado. También se reprodujeron dos errores de inventario. La última copia de un archivo seguía marcada como duplicada y el analizador seguía contando un archivo eliminado.

Una segunda revisión añadió los hallazgos F09 a F16. El más grave es F09: al desinstalar una aplicación, Magnífico puede incluir en el borrado los datos de otra instalada.

El [limpiador principal](../src/services/cleaner.rs) ya compara los archivos con el inventario revisado. El [analizador de almacenamiento](../src/services/storage_analyzer.rs) usa otra ruta de eliminación. Conviene compartir las comprobaciones entre ambos antes de optimizar la interfaz.

La medición de rendimiento más relevante fue de **188 ms para actualizar 1.000 rutas** en una compilación de desarrollo. La actualización se ejecuta en el hilo de la interfaz y puede interrumpir la animación. Falta medir la versión optimizada en el escritorio.

## Alcance y evidencia

La revisión abarcó 84 archivos Rust, incluido el script de compilación. El inventario estático identificó 1.506 declaraciones de funciones, incluidas las de prueba. La revisión detallada se concentró en eliminación, escaneo, caché, configuración e interfaz. El recuento de declaraciones no equivale a una prueba individual de cada función.

| Verificación | Resultado |
|---|---|
| Suite existente, ejecutada en serie | 260 pruebas aprobadas, 0 fallidas y 4 omitidas |
| Clippy sobre todos los objetivos | Sin advertencias |
| Pruebas exploratorias con archivos temporales | 9 errores reproducidos: F01 a F04 y F09 a F13 |
| Medición de actualización del analizador | 3 tamaños de lote con 500 elementos visibles |

Las pruebas exploratorias se retiraron al terminar la auditoría. Los nueve casos reproducidos aún deben incorporarse a la suite como pruebas de regresión. Este informe documenta el estado observado antes de aplicar las correcciones propuestas.

## 1. Errores reproducidos

### F01 · Crítica · Se eliminan archivos nuevos dentro de una carpeta

**Prueba.** Se escaneó una carpeta con un archivo, se creó otro dentro de ella y se ejecutó el borrado permanente de la carpeta. El segundo archivo desapareció. El resultado registró un objetivo procesado y cero fallos.

**Causa.** En [storage_analyzer.rs](../src/services/storage_analyzer.rs), `validate_trash_target` comprueba la carpeta seleccionada. Después, `delete_target` recorre el contenido que existe en ese momento. La lista visible puede omitir archivos por tamaño o por el límite de hijos.

**Corrección y comprobación.** Conservar un inventario completo de las entradas autorizadas, independiente de la vista. Si falta ese inventario o cambia el contenido, detener la operación sobre la carpeta y solicitar una nueva revisión. Probar también con archivos pequeños y subcarpetas creadas después del escaneo.

### F02 · Crítica · Se elimina un archivo modificado tras el escaneo

**Prueba.** Se escaneó un archivo de 4 bytes y se amplió a 65.536 bytes sin cambiar su inodo. El borrado permanente lo eliminó y registró 4.096 bytes, el espacio asignado en la lectura inicial.

**Causa.** [TrashTarget](../src/services/storage_analyzer.rs) conserva dispositivo, inodo, tipo y tamaño. La validación no compara la longitud lógica ni la fecha de modificación con las del escaneo. El espacio asignado en disco puede diferir de la longitud lógica.

**Corrección y comprobación.** Registrar longitud lógica y fecha de modificación con precisión de nanosegundos. Volver a comprobarlas junto con la identidad antes de actuar. Probar tanto un cambio de longitud como una edición del mismo tamaño. Los elementos modificados deben conservarse y figurar como omitidos.

### F03 · Alta · La última copia sigue marcada como duplicada

**Prueba.** Se crearon dos archivos idénticos, se detectó el grupo y se eliminó una copia. El inventario conservó un solo archivo y siguió clasificándolo como duplicado.

**Causa.** [ReviewScanStore](../src/ui/review_scan_store.rs) convierte los grupos en un conjunto de rutas. Al eliminar una ruta, pierde la información necesaria para saber si queda otra copia. La [vista de archivos grandes](../src/ui/large_files_page.rs) usa ese conjunto para filtrar.

**Corrección y comprobación.** Mantener la relación entre grupo y rutas. Cuando queden menos de dos copias, quitar la etiqueta de duplicado. Verificar grupos de dos y tres archivos, incluidas eliminaciones consecutivas sin reescanear.

### F04 · Alta · El analizador conserva archivos y bytes ya eliminados

**Prueba.** Se escaneó un archivo de 1 byte con un filtro mínimo de 100.000 bytes. Tras eliminarlo y aplicar la actualización, la caché indicaba 1 archivo y 4.155 bytes. Un nuevo escaneo del mismo directorio indicó 0 archivos y 40 bytes. Los valores dependen del sistema de archivos.

**Causa.** [StorageAnalysis::apply_removed](../src/services/storage_analyzer.rs) descuenta bytes de rutas ocultas sin ajustar el contador de archivos. El análisis usa espacio asignado, mientras que algunas actualizaciones aportan tamaños lógicos.

**Corrección y comprobación.** Usar la misma unidad para escanear y descontar. Conservar acumulados de las entradas ocultas o recalcular la carpeta afectada. Comparar con un escaneo nuevo y verificar que repetir la misma actualización no descuente dos veces.

### F09 · Crítica · Desinstalar una aplicación incluye los datos de otra

**Prueba.** En una carpeta personal temporal se crearon lanzadores de VSCodium, Visual Studio Code, PyCharm e IntelliJ IDEA, junto con sus carpetas de configuración. El inventario asignó a VSCodium `.config/VSCodium` y `.config/Code`. IntelliJ IDEA recibió toda la carpeta `.config/JetBrains`, que comparte con PyCharm. No se ejecutó ninguna desinstalación.

**Causa.** `normalize` y `alias`, en [app_leftovers.rs](../src/services/app_leftovers.rs), dan la misma clave a aplicaciones distintas. En [app_uninstall.rs](../src/services/app_uninstall.rs), la primera aplicación con esa clave se queda con todas las carpetas. La opción de borrar datos aparece activada en la [confirmación](../src/ui/uninstaller_page.rs). El diálogo muestra las rutas, pero no avisa de que pertenecen a otra aplicación.

**Corrección y comprobación.** Usar los alias solo para reconocer restos y exigir una coincidencia propia para asignar datos a una aplicación. No ofrecer carpetas que comparta otra aplicación instalada. Probar VSCodium con Visual Studio Code y dos programas de JetBrains.

### F10 · Alta · El borrado seguro vacía archivos en uso

**Prueba.** Otro proceso mantuvo abierto un archivo de 8.192 bytes mientras se eliminaba con borrado seguro. La operación terminó sin fallos y el archivo abierto quedó con 0 bytes.

**Causa.** [remove_with_progress](../src/services/storage_analyzer.rs) no consulta los archivos abiertos, a diferencia del [limpiador principal](../src/services/cleaner.rs). Afecta a archivos grandes, analizador, modelos, juegos y desinstalación. Los restos de aplicaciones tienen una comprobación propia. El borrado seguro es el [método predeterminado](../src/models/settings.rs).

**Corrección y comprobación.** Omitir los archivos en uso e informarlo. Probar un archivo suelto y otro dentro de una carpeta seleccionada, ambos abiertos por otro proceso.

### F11 · Alta en openSUSE · El núcleo en ejecución puede entrar en la lista de borrado

**Prueba.** Con tres núcleos simulados y dos por conservar, la versión en ejecución `6.4.0-150600.23.7-default` no se reconoció como `6.4.0-150600.23.7.3.x86_64`. Su paquete quedó entre los retirables. No se probó en un sistema openSUSE ni se ejecutó `zypper`.

**Causa.** `parse_rpm_kernels`, en [kernel_cleanup.rs](../src/services/kernel_cleanup.rs), exige que la salida de `uname -r` sea igual a la versión del paquete RPM. En openSUSE tienen formatos distintos.

**Corrección y comprobación.** Consultar qué paquete posee el núcleo en ejecución. Si no se puede identificar, no ofrecer la limpieza. Probar con versiones de Fedora y openSUSE.

### F12 · Media · Un borrado seguro fallido destruye el contenido

**Prueba.** Se intentó eliminar un archivo dentro de una carpeta de solo lectura. El resultado indicó "Permission denied" y el archivo siguió en su sitio, con 0 bytes. Ocurrió tanto en el motor común como en el limpiador principal. El borrado permanente conservó el contenido.

**Causa.** [secure_delete_file](../src/services/secure_delete.rs) sobrescribe y trunca el archivo antes de comprobar que puede renombrarlo y retirarlo.

**Corrección y comprobación.** Renombrar antes de sobrescribir. Si falla un paso posterior, informar de que el contenido se perdió. Repetir la prueba en una carpeta de solo lectura y confirmar que el archivo queda intacto.

### F13 · Media · Los archivos grandes de otro disco no se pueden borrar

**Prueba.** El motor común rechazó un archivo situado fuera de la raíz indicada. Se probó la función, no la pantalla con un segundo disco.

**Causa.** La [búsqueda](../src/ui/review_scan_store.rs) usa las raíces del disco elegido, pero la [vista de archivos grandes](../src/ui/large_files_page.rs) siempre pasa la carpeta personal como raíz del borrado.

**Corrección y comprobación.** Conservar la raíz con la que se encontró cada archivo y usarla al eliminar. Probar con un segundo punto de montaje.

## 2. Otros riesgos de funcionamiento

Los siguientes hallazgos proceden de la lectura del código. Su prioridad refleja el impacto potencial, no una frecuencia medida.

| ID y prioridad | Hallazgo | Acción y criterio de aceptación |
|---|---|---|
| F05 · Alta | En [delete_target](../src/services/storage_analyzer.rs), un fallo intermedio detiene el recorrido. El resultado puede omitir archivos que ya se retiraron. | Registrar cada éxito o invalidar el subárbol. Simular un fallo después del primer borrado y comparar el informe con el disco. |
| F06 · Alta | En [CleanScanStore::request_delayed](../src/ui/clean_scan_store.rs), si el canal se cierra sin resultado, el estado de carga puede quedar activo y bloquear a quienes esperan. | Finalizar la carga en todas las salidas, avisar a los observadores y permitir reintentar. Probar el cierre del canal sin respuesta. |
| F07 · Media | En [secure_delete_file](../src/services/secure_delete.rs), cancelar interrumpe la sobrescritura, pero el archivo iniciado se retira y puede registrarse como sobrescrito. Es un comportamiento deliberado que requiere una indicación precisa. | Distinguir sobrescritura completa e interrumpida. Comprobar que la cancelación impide iniciar el siguiente archivo y que el informe describe el resultado real. |
| F08 · Media | En [Storage::update_and_save](../src/storage.rs), dos escrituras concurrentes pueden terminar en orden inverso y dejar en disco una versión anterior. | Serializar los guardados por archivo y comprobar que al reiniciar se conserva la última actualización aceptada. |
| F14 · Media | En la [vista de archivos grandes](../src/ui/large_files_page.rs), "Seleccionar todo" con el filtro de duplicados marca todas las copias, incluida la que convendría conservar. | Dejar sin marcar una copia por grupo. Comprobar grupos de dos y tres archivos. |
| F15 · Media | La limpieza de [clean_workflow.rs](../src/ui/clean_workflow.rs) y `remove_with_progress` no ofrecen forma de cancelar. En la ventana principal, [CleanProgressWindow](../src/ui/clean_progress.rs) tampoco muestra la barra de progreso. | Conectar un botón de cancelar y mostrar el avance. Comprobar que cancelar impide iniciar el siguiente archivo. |
| F16 · Baja | En [uninstall_with_progress](../src/services/app_uninstall.rs), el espacio liberado cuenta el paquete y omite los datos borrados con él. Las limpiezas por comando de `clean_workflow.rs` no suman espacio al resumen. | Sumar ambos importes o volver a leer el espacio libre al terminar. Comparar el resumen con el disco. |

**Alcance compartido.** Además del analizador, la función `remove_with_progress` interviene en [archivos grandes](../src/ui/large_files_page.rs), [desinstalación](../src/services/app_uninstall.rs), [restos de aplicaciones](../src/services/app_leftovers.rs) y [modelos y juegos](../src/services/review_items.rs). Los casos F01 y F02 se reprodujeron en el motor común con borrado permanente. Falta verificar por separado cada pantalla, la papelera y el borrado seguro.

## 3. Rendimiento

### R01 · Alta · Actualización del árbol después de eliminar

Se midió únicamente el tiempo de `StorageAnalysis::apply_removed` con 500 archivos visibles y lotes sintéticos de rutas ocultas. Se realizó una medición por tamaño en modo de desarrollo.

| Rutas de la actualización | Tiempo observado |
|---:|---:|
| 100 | 19,9 ms |
| 500 | 93,4 ms |
| 1.000 | 188,0 ms |

[MainWindow::apply_removed](../src/ui/main_window.rs) llama a la [vista del analizador](../src/ui/storage_analyzer_page.rs), que actualiza el árbol en el hilo de GTK. Las búsquedas repetidas por ruta y los recorridos de hijos aumentan el trabajo. Estas mediciones no incluyen el borrado en disco ni el dibujo de la interfaz.

**Propuesta.** Agrupar descuentos por directorio, indexar las rutas y recorrer una sola vez los nodos afectados. Preparar el cálculo fuera del hilo de GTK y aplicar el resultado solo si sigue vigente el inventario de origen.

**Validación.** Repetir cada lote en modo optimizado, con el mismo conjunto de archivos antes y después del cambio. Registrar la mediana, el percentil 95 y el tiempo de bloqueo del hilo gráfico. A 60 Hz, cada fotograma dispone de unos 16,7 ms para todo el trabajo de interfaz.

### R02–R04 · Oportunidades pendientes de medición

| ID y prioridad | Trabajo detectado | Mejora y medición propuesta |
|---|---|---|
| R02 · Alta | [ReviewScanStore::scan](../src/ui/review_scan_store.rs) recorre cada raíz para buscar archivos grandes y vuelve a recorrerla para detectar duplicados. | Compartir la lectura de metadatos y mantener los filtros propios de cada búsqueda. Comparar tiempo, entradas leídas y resultados por categoría. |
| R03 · Alta | [LargeFilesPage::render](../src/ui/large_files_page.rs) filtra y clona archivos para contar nueve categorías. Después reconstruye las filas. | Calcular los contadores en una pasada, reutilizar filas y medir la latencia al escribir, filtrar y seleccionar. |
| R04 · Media | Los [controles de ajustes](../src/ui/settings_page.rs) pueden llamar a [save_from](../src/storage.rs) en el hilo gráfico. Cada guardado serializa y sincroniza los datos con el disco. | Agrupar cambios rápidos en una cola ordenada, conservar el reemplazo atómico y completar los guardados al cerrar. Medir la respuesta de los controles y verificar el estado tras reiniciar. |

## 4. Plan de intervención

| Orden | Trabajo | Condición para avanzar |
|---|---|---|
| 1 | Impedir que se borren datos no revisados o de otra aplicación. F01, F02 y F09. | Ningún archivo nuevo o modificado se elimina en las pruebas. Cada aplicación recibe solo sus propios datos. |
| 2 | Corregir el motor común de borrado y registrar resultados parciales. F05, F10, F12 y F13. | El informe coincide con el disco tras un fallo parcial. Los archivos en uso se conservan y los de otro disco se pueden eliminar. |
| 3 | Proteger el núcleo en ejecución. F11. | El núcleo activo nunca figura como retirable en los formatos de Fedora y openSUSE. |
| 4 | Corregir duplicados, contadores y estados de carga. F03, F04, F06 y F14. | La vista coincide con un nuevo análisis y permite reintentar después de un fallo. "Seleccionar todo" conserva una copia por grupo. |
| 5 | Reducir las pausas al eliminar y filtrar. R01 y R03. | Las mediciones comparables muestran menor bloqueo de GTK sin alterar la selección ni los totales. |
| 6 | Compartir el escaneo y ordenar los guardados. R02, R04 y F08. | Se conservan los resultados de búsqueda y las últimas preferencias después de reiniciar. |
| 7 | Completar la cancelación y el progreso. F07 y F15. | El informe distingue una sobrescritura interrumpida y cancelar impide iniciar el siguiente archivo. |
| 8 | Ajustar el espacio liberado y consolidar pruebas. F16. | El resumen coincide con el disco y la suite incluye los casos reproducidos. |

### Mantenimiento posterior

Conviene dividir primero las funciones que mezclan ejecución, actualización de estado y presentación. La longitud orienta la revisión y por sí sola no demuestra un problema de rendimiento.

| Función | Líneas aproximadas |
|---|---:|
| [main_window.rs · setup_ui](../src/ui/main_window.rs) | 335 |
| [dashboard_page.rs · execute_clean_parts](../src/ui/dashboard_page.rs) | 317 |
| [overview_page.rs · render](../src/ui/overview_page.rs) | 305 |
| [clean_sources.rs · scan_every_disk](../src/services/clean_sources.rs) | 268 |
| [cleanup_log_page.rs · set_result](../src/ui/cleanup_log_page.rs) | 257 |
| [custom_page.rs · show_add_dialog](../src/ui/custom_page.rs) | 244 |
| [uninstaller_page.rs · confirm](../src/ui/uninstaller_page.rs) | 235 |

## 5. Comprobación de referencia

Desde la raíz del repositorio, estos comandos reproducen las verificaciones generales realizadas durante la auditoría.

```bash
cargo test --offline -- --test-threads=1
cargo clippy --offline --all-targets -- -D warnings
```

Para repetir los casos exploratorios, usar directorios temporales aislados y comparar el inventario inicial, el resultado de la operación y un escaneo posterior. Las pruebas generales por sí solas no cubren los nueve errores reproducidos.

## 6. Verificación posterior

La suite pasó de 260 a **272 pruebas aprobadas**, con 0 fallos en la ejecución en serie y 4 pruebas omitidas. Clippy, el formato y la comprobación de espacios de Git pasaron. Las pruebas usan directorios temporales y salidas simuladas de gestores de paquetes.

| Hallazgos | Cambios y comprobaciones |
|---|---|
| F01, F02, F05 y F10 | El motor común valida las rutas del árbol, identidad, longitud lógica y fecha de modificación de los archivos. Comprueba archivos abiertos por otros procesos visibles en Linux. Si un borrado falla a mitad del recorrido, comunica los hijos retirados. Se probaron carpetas con archivos nuevos, archivos editados, archivos abiertos y fallos parciales. |
| F03, F13, F14 y R02–R03 | Una misma lectura alimenta el inventario de archivos grandes y los candidatos a duplicados. Se conserva la raíz de origen y una copia preferida por grupo. El filtro de duplicados reserva esa copia al seleccionar todo. La vista reutiliza filas y calcula los contadores en una pasada. Se probaron grupos de dos y tres copias y una raíz temporal fuera de la carpeta personal. |
| F04 y R01 | El analizador conserva un índice de rutas, incluso de archivos pequeños ocultos. Agrupa los descuentos por ancestro fuera del hilo de GTK y descarta resultados obsoletos. Las pruebas comparan los totales con un nuevo escaneo y comprueban que una notificación repetida no descuente dos veces. |
| F06 | Si el trabajador se cierra sin resultado, se desactiva la carga, se avisa a quienes esperan y se permite reintentar. Se simuló un fallo del trabajador seguido de un escaneo correcto. |
| F07, F12 y F15 | La interfaz ofrece progreso y cancelación. El borrado seguro renombra antes de sobrescribir. Si se cancela una operación iniciada, termina el archivo actual y detiene el lote antes del siguiente. Un comando externo en ejecución puede tardar en finalizar. Se probaron permisos de solo lectura y cancelación previa. |
| F08 y R04 | Las escrituras se serializan. Los ajustes de la interfaz se agrupan durante 100 ms y se guardan en segundo plano. Al salir se sincroniza la última versión. Una prueba verifica la configuración en disco después de 40 cambios seguidos. |
| F09 | Solo se asignan directorios con coincidencia propia y única. Se excluye el directorio compartido de JetBrains. La opción de retirar datos adicionales queda desmarcada inicialmente. Se probaron Code, VSCodium, IntelliJ IDEA y PyCharm. |
| F11 | Se consulta el RPM propietario de la imagen activa. Sin coincidencia verificable se bloquea el plan. Se probaron formatos de Fedora y openSUSE, incluida una consulta sin propietario. |
| F16 | Se suman los datos retirados al tamaño del paquete y se incluyen los importes de los comandos completados. Son estimaciones del inventario. El espacio físico recuperado puede diferir. |

### Tiempo de actualización del inventario

La prueba `indexed_update_on_wide_directory` crea 1.500 archivos temporales, limita la vista a 500 hijos, elimina 1.000 archivos y mide solo la actualización del árbol. En siete ejecuciones de desarrollo, la mediana fue de **4,53 ms** y el intervalo fue de **4,37 a 5,74 ms**. La medición inicial de 188 ms utilizó otras rutas sintéticas. Los escenarios no permiten calcular un porcentaje de mejora comparable.

```bash
cargo test --offline indexed_update_on_wide_directory -- --nocapture
cargo fmt --check
git diff --check
```

### Límites y pruebas pendientes

- La validación de GTK requiere un escritorio. Al intentar ejecutar la prueba de controles bajo Xvfb, el entorno impidió crear el socket de pantalla. Las dos pruebas que leen la carpeta personal real se mantuvieron omitidas.
- Queda por probar la interacción en un segundo disco físico y la identificación del núcleo en instalaciones reales de Fedora y openSUSE. No se ejecutaron desinstalaciones de paquetes.
- El índice completo consume memoria proporcional al número de entradas. Conviene medir el uso de memoria y la latencia de la interfaz con árboles grandes en una compilación optimizada.
- La comprobación del inventario y la operación del sistema de archivos son pasos separados. Los cambios concurrentes posteriores a la validación siguen siendo una limitación, especialmente al mover una carpeta completa a la papelera.
