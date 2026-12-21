// Narrow screens: the side panel is a drawer over the editor and the bottom panel starts closed.

(() => {
  const narrow = matchMedia('(max-width: 700px)');
  const side = document.getElementById('sidebar'), sash = document.getElementById('sash-side');
  const close = () => { side.classList.add('collapsed'); sash.hidden = true; };
  const adapt = () => {
    if (narrow.matches) { close(); document.getElementById('panel').classList.add('collapsed'); }
    else { side.classList.remove('collapsed'); sash.hidden = false; }
  };
  narrow.addEventListener('change', adapt);
  // After main.js has started the interface, which opens the panels again.
  addEventListener('load', () => narrow.matches && adapt());
  // Picking a file or touching the editor closes the drawer.
  document.getElementById('tree').addEventListener('click', (e) => {
    const node = e.target.closest('.node');
    // Folders show a twist; only files close it.
    if (narrow.matches && node && !node.querySelector('.twist').textContent) close();
  });
  document.getElementById('editor-host').addEventListener('pointerdown', () => narrow.matches && close());
})();
