// Runs in a live sketch, before its own scripts: the page server puts it there. So it hears first of
// a key, and of the pointer or the focus leaving, by which the sketch might close a menu.

for (const name of ['blur', 'focusout', 'pointerout', 'pointerleave', 'mouseout', 'mouseleave']) {
  addEventListener(name, (event) => {
    if (frameElement?.tellsOfLeaving === false) event.stopImmediatePropagation()
  }, true)
}
addEventListener('keydown', (event) => frameElement?.onSketchKey?.(event), true)
