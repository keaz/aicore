import * as path from 'node:path';
import Mocha = require('mocha');

export function run(): Promise<void> {
  const mocha = new Mocha({
    ui: 'tdd',
    color: true,
    timeout: 60_000,
  });

  // `runTest.ts` starts VS Code once for each file, because each one has its own workspace.
  mocha.addFile(path.resolve(__dirname, process.env.LIYANA_TEST_FILE ?? 'extension.test'));

  return new Promise((resolve, reject) => {
    mocha.run((failures) => {
      if (failures > 0) {
        reject(new Error(`${failures} extension test(s) failed.`));
        return;
      }
      resolve();
    });
  });
}
