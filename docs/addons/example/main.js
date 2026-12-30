// Runs in a sandboxed iframe. `lane.call` is the only bridge to the launcher.
lane.call('instances.list')
  .then((list) => { document.getElementById('out').textContent = `Instances: ${list.length}`; lane.resize(); })
  .catch((err) => { document.getElementById('out').textContent = String(err); });
