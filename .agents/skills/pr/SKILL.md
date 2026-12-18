---
name: pr
description: Redactar o actualizar el cuerpo de una PR, con capturas o vídeo cuando el cambio se ve en pantalla.
metadata:
  credits:
    skill: show-me
    author: Dex Horthy
    organisation: Humanlayer
    url: "https://github.com/humanlayer/skills/blob/main/plugins/show-me/skills/show-me/SKILL.md"
---

# Cuerpo de una PR

Si el repositorio tiene `.github/PULL_REQUEST_TEMPLATE.md`, rellena esa
plantilla y conserva todos sus bloques, también los que siguen un criterio
propio del repo (por ejemplo, el editorial). Si no la tiene, usa esta:

```markdown
## Resumen

<diagrama, diff esquemático o árbol>

## Evidencia

- **Antes:** <captura, vídeo, salida o prueba que falla>
- **Después:** <captura, vídeo, salida o prueba que pasa>

## Riesgos de integración

- **Reversibilidad:** <puerta de doble sentido / de un sentido>
- **Alcance del impacto:** <una palabra, y una frase si hace falta>
```

Prosa breve, sin preámbulos, con el vocabulario de `GLOSSARY.md` si existe.
El cuerpo está terminado cuando cada sección tiene contenido o un «No aplica»
con su motivo.

## Resumen

La vista más pequeña que deje clara la idea: pseudocódigo, árbol de llamadas,
árbol de componentes o de ficheros, Mermaid o un `diff` de cualquiera de ellos.
Cuándo usar cada una y ejemplos: [references/vistas.md](references/vistas.md).
Cada vista va junto a la frase que apoya.

## Evidencia

Prueba concreta de que el cambio funciona, con antes y después.

- **Cambio visible**, el que un usuario verá en pantalla: la PR lleva la
  etiqueta `ui-change` y la evidencia son capturas o vídeo. Sigue
  [references/evidencia-visual.md](references/evidencia-visual.md). Está
  terminada cuando la PR publicada muestra cada captura y vídeo y no conserva
  ninguna ruta local.
- **Resto de cambios:** la prueba exacta que falla en la base y pasa en la
  rama, en pseudocódigo, o la salida del comando que lo demuestra.

## Riesgos de integración

- **Reversibilidad.** Puerta de doble sentido: revertir la PR basta. Puerta de
  un sentido: migraciones que borran o transforman datos, escrituras en
  sistemas externos o decisiones difíciles de deshacer; explica qué haría
  falta para volver atrás.
- **Alcance del impacto.** Usuarios, partners, flujos e integraciones que
  pueden notar el cambio: también saltos de maquetación y móvil.
