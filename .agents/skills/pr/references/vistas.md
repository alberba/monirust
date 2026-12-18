# Vistas para el resumen

Elige la más pequeña que deje clara la idea. Muestra solo las llamadas,
ficheros, props, estados y fronteras que explican el cambio. Casi siempre basta
una, a veces dos.

**Lógica o algoritmo:** pseudocódigo.

```text
on(save)
  if content is unchanged
    return cached result
  write new content
  return fresh result
```

**Flujo de ejecución:** árbol de llamadas.

```text
submitForm
  createSession
    persistPrompt
  navigateToSession
```

**Estructura de la interfaz:** árbol de componentes o plantillas, con el
estado y los módulos que importan.

```text
product_detail.html
  _includes/price_table.html   (precios por cantidad)
  _includes/stock_badge.html
```

**Responsabilidad de ficheros o refactor amplio:** árbol de ficheros poco
profundo.

```text
app/sync/
├── erp/        # habla con cada ERP
└── tasks.py    # programa las sincronizaciones
```

**Interacción entre piezas o flujo de datos:** Mermaid.

```mermaid
sequenceDiagram
    participant Web
    participant ERP
    Web->>ERP: pide precio por cantidad
    ERP-->>Web: tramos
```

**Lo que cambia sobre una forma que ya existe:** `diff` de cualquiera de las
vistas anteriores.

```diff
 on(save)
-  write content
+  if content is unchanged
+    return cached result
+  write new content
```

**Bloque completo:** cuando casi todo es nuevo, cuando omitir contexto
escondería el orden o el dueño, o cuando el lector necesita la forma exacta
para copiarla.
