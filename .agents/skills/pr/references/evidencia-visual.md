# Evidencia visual

Para un cambio que un usuario verá en pantalla. Marca la PR con
`gh pr edit <N> --add-label ui-change`. En los repos con el check «Evidencia
visual», la PR falla mientras su descripción no tenga un adjunto.

## 1. Capturar

- **Receta del repo:** sigue `docs/TESTING.md#ver-una-pantalla-en-local` si
  existe, porque da la sesión sin pasar por el acceso y el puerto del stack. Si
  no existe, usa Playwright contra el stack local.
- **Formato:** imagen para un cambio estático. Vídeo `.webm` para una
  interacción: escribir, tabular, abrir y cerrar, transiciones. El vídeo dura
  pocos segundos y empieza y acaba con una pausa breve en el estado de reposo.
- **Antes y después comparables:** antes en un worktree de la rama base,
  después en la rama, con los mismos datos, viewport y pasos. Usa escritorio
  (1440×900) siempre y añade móvil (390×844) cuando cambie la maquetación.
  Cuando el cambio afecte a una zona, captura esa misma región en los dos
  (`locator.screenshot()`) para que las dos imágenes tengan la misma altura.
- **Datos de demo:** nombres, precios e importes inventados. Si la base local
  viene de una copia de producción, crea los datos de demo antes de capturar.
- **Dónde:** en `captures/` en la raíz del repo, ignorado por git, con nombres
  sin espacios: `captures/escritorio-antes.png`, `captures/tabulador-despues.webm`.

## 2. Escribir el bloque

La evidencia va en la sección de evidencia del cuerpo, entre los marcadores.
Las imágenes, en una tabla Antes | Después. Cada vídeo, solo en su línea, que
es donde GitHub pinta el reproductor:

```markdown
<!-- evidencia:inicio -->
| Antes | Después |
| --- | --- |
| ![Escritorio antes](./captures/escritorio-antes.png) | ![Escritorio después](./captures/escritorio-despues.png) |

**Antes**

![Antes](./captures/tabulador-antes.webm)

**Después**

![Después](./captures/tabulador-despues.webm)
<!-- evidencia:fin -->
```

Un cambio sin estado anterior (una pantalla nueva) lleva solo el después.
Al actualizar una PR, sustituye el bloque entre los marcadores y deja intacto
el resto del cuerpo.

## 3. Publicar

Con el cuerpo en un fichero de la raíz del repo, para que las rutas
`./captures/...` se resuelvan:

```bash
gh pr view <N> --json body --jq .body > cuerpo.md   # al actualizar
# edita cuerpo.md
gh pr edit <N> --body-file cuerpo.md \
  --attach captures/escritorio-antes.png --attach captures/escritorio-despues.png \
  --attach captures/tabulador-antes.webm --attach captures/tabulador-despues.webm
```

`gh` sube cada fichero y cambia su ruta local por la URL de
`github.com/user-attachments/assets/...`. Para crear la PR, el mismo
`--body-file` y los mismos `--attach` sirven con `gh pr create`.

Comprueba el resultado con `gh pr view <N> --json body --jq .body`: hay una URL
de `user-attachments` por cada fichero y no queda ninguna ruta `./captures/`.
Si alguna subida falló, `gh` acaba con error: repite el `gh pr edit` solo con
los ficheros que faltan.
