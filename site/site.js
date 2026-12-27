// Adds a copy button to every command block. Without JavaScript the blocks are plain text.
let last = '';

for (const block of document.querySelectorAll('.code')) {
  const pre = block.querySelector('pre');
  const text = pre.textContent.trim();
  const box = document.createElement('span');
  const button = document.createElement('button');
  const tip = document.createElement('span');
  box.className = 'copy';
  button.type = 'button';
  button.textContent = 'Copy';
  const lines = text.split('\n');
  const more = lines.length > 1 ? ` and ${lines.length - 1} more line${lines.length > 2 ? 's' : ''}` : '';
  button.setAttribute('aria-label', `Copy ${pre.dataset.label || lines[0] + more}`);
  // The live region sits outside the button: status text inside a button isn't reliably announced.
  tip.className = 'tip';
  tip.setAttribute('role', 'status');
  box.append(button, tip);
  block.append(box);

  let timer;
  button.addEventListener('click', async () => {
    let message = 'Copied';
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      message = 'Copy failed';
    }
    clearTimeout(timer);
    // VoiceOver skips a message identical to the last one, so make a repeat differ.
    if (message === last) message += '\u00A0';
    last = message;
    tip.textContent = '';
    setTimeout(() => { tip.textContent = message; }, 50);
    timer = setTimeout(() => { tip.textContent = ''; }, 2000);
  });
}
