import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { runTests } from '@vscode/test-electron';

/** The project that `suite/compiler.test.ts` opens. */
const PROJECT = {
  'liyana.toml': '[package]\nname = "shop"\nmain = "src/main.liy"\n',
  'src/main.liy': [
    'module shop.main;',
    '',
    'import shop.stock;',
    '',
    'fn main() -> Int {',
    '    let twice = stock.double(21);',
    '    let more = twice + 1;',
    '    if more == 43 {',
    '        0',
    '    } else {',
    '        1',
    '    }',
    '}',
    '',
  ].join('\n'),
  'src/shop/stock.liy': [
    'module shop.stock;',
    '',
    'pub fn double(amount: Int) -> Int {',
    '    amount * 2',
    '}',
    '',
  ].join('\n'),
  'former.aic': [
    'fn main() -> Int {',
    '    let twice = 42;',
    '    let more = twice + 1;',
    '    if more == 43 {',
    '        0',
    '    } else {',
    '        1',
    '    }',
    '}',
    '',
  ].join('\n'),
};

/**
 * Runs the tests of the extension. `LIYANA_TEST_VSCODE` is the program of an installed VS Code,
 * instead of a download. With `LIYANA_TEST_COMPILER`, the path of `liyana`, the tests with a
 * real compiler run too. They need `lldb-dap`: in the PATH or in `LIYANA_DEBUG_ADAPTER`.
 */
async function main(): Promise<void> {
  const extensionDevelopmentPath = path.resolve(__dirname, '../../');
  const extensionTestsPath = path.resolve(__dirname, './suite/index');
  const compiler = process.env.LIYANA_TEST_COMPILER;
  // VS Code opens a socket in its folder, and the path of a socket has at most 103 bytes.
  const temporary = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), 'liyana-'));
  const run = (file: string, workspace: string) =>
    runTests({
      vscodeExecutablePath: process.env.LIYANA_TEST_VSCODE,
      extensionDevelopmentPath,
      extensionTestsPath,
      extensionTestsEnv: { LIYANA_TEST_FILE: file },
      launchArgs: [workspace, '--disable-extensions', `--user-data-dir=${temporary}/user`],
    });

  try {
    await run('extension.test', path.resolve(extensionDevelopmentPath, 'src/test/fixtures/workspace'));
    if (compiler) {
      const project = path.join(temporary, 'shop');
      for (const [name, text] of Object.entries(PROJECT)) {
        fs.mkdirSync(path.dirname(path.join(project, name)), { recursive: true });
        fs.writeFileSync(path.join(project, name), text);
      }
      await run('compiler.test', project);
    }
  } finally {
    fs.rmSync(temporary, { recursive: true, force: true });
  }
}

main().catch((error: unknown) => {
  console.error('Failed to run VS Code extension tests.');
  console.error(error);
  process.exit(1);
});
