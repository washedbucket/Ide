// This is the entry file of the editor front end. It imports the application shell from `app.js`, loads the feature module `features.js` for its side effects, and starts the editor by calling `main()`.
//
//
// - `import { main } from './app.js'`: the application start-up function.
// - `import './features.js'`: registers the refactoring and feature commands.
// - `main()`: starts the editor.

import { main } from './app.js';
import './features.js';

main();
