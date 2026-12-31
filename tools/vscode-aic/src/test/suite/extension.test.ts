import * as assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import * as vscode from 'vscode';

const EXTENSION_ID = 'keaz.aic-language-tools';

async function waitFor<T>(
  label: string,
  probe: () => Promise<T | undefined>,
  timeoutMs = 15_000,
  intervalMs = 200
): Promise<T> {
  const started = Date.now();
  while (Date.now() - started <= timeoutMs) {
    const result = await probe();
    if (result !== undefined) {
      return result;
    }
    await new Promise((resolve) => setTimeout(resolve, intervalMs));
  }
  throw new Error(`Timed out waiting for ${label} after ${timeoutMs}ms`);
}

/** The settings that the mock server got last, or `none`. */
async function settingsOfServer(uri: vscode.Uri): Promise<string | undefined> {
  const result = await vscode.commands.executeCommand<vscode.CompletionList>(
    'vscode.executeCompletionItemProvider',
    uri,
    new vscode.Position(0, 0)
  );
  return result?.items.find((item) => item.label === 'mockSettings')?.detail;
}

async function fetchCompletionLabels(uri: vscode.Uri): Promise<string[]> {
  const result = await vscode.commands.executeCommand<vscode.CompletionList>(
    'vscode.executeCompletionItemProvider',
    uri,
    new vscode.Position(0, 0)
  );
  return (result?.items ?? []).map((item) => String(item.label));
}

suite('Liyana VSCode Extension Integration', () => {
  let extension: vscode.Extension<unknown>;
  let workspaceRoot: string;
  let mainUri: vscode.Uri;
  let invalidUri: vscode.Uri;

  suiteSetup(async () => {
    const workspaceFolder = vscode.workspace.workspaceFolders?.[0];
    assert.ok(workspaceFolder, 'expected integration test workspace to be opened');
    workspaceRoot = workspaceFolder.uri.fsPath;

    const loadedExtension = vscode.extensions.getExtension(EXTENSION_ID);
    assert.ok(loadedExtension, `expected extension ${EXTENSION_ID} to be discoverable`);
    extension = loadedExtension;

    const mockServerPath = path.join(
      extension.extensionPath,
      'dist',
      'test',
      'fixtures',
      'mockServer.js'
    );
    assert.ok(fs.existsSync(mockServerPath), `mock LSP server missing: ${mockServerPath}`);

    const config = vscode.workspace.getConfiguration('liyana');
    await config.update('server.path', 'node', vscode.ConfigurationTarget.Global);
    await config.update('server.args', [mockServerPath], vscode.ConfigurationTarget.Global);
    await config.update('trace.server', 'off', vscode.ConfigurationTarget.Global);

    mainUri = vscode.Uri.file(path.join(workspaceRoot, 'main.liy'));
    invalidUri = vscode.Uri.file(path.join(workspaceRoot, 'invalid.liy'));

    const mainDocument = await vscode.workspace.openTextDocument(mainUri);
    await vscode.window.showTextDocument(mainDocument);
    await extension.activate();
  });

  suiteTeardown(async () => {
    const config = vscode.workspace.getConfiguration('liyana');
    await config.update('server.path', undefined, vscode.ConfigurationTarget.Global);
    await config.update('server.args', undefined, vscode.ConfigurationTarget.Global);
    await config.update('trace.server', undefined, vscode.ConfigurationTarget.Global);
  });

  test('extension activates on .liy file open', async () => {
    const doc = await vscode.workspace.openTextDocument(mainUri);
    await vscode.window.showTextDocument(doc);
    assert.equal(doc.languageId, 'liyana');
    assert.equal(extension.isActive, true);
  });

  test('LSP client starts and returns completion items', async () => {
    const completionList = await waitFor(
      'completion response',
      async () => {
        const result = await vscode.commands.executeCommand<vscode.CompletionList>(
          'vscode.executeCompletionItemProvider',
          mainUri,
          new vscode.Position(0, 0)
        );
        if (!result || result.items.length === 0) {
          return undefined;
        }
        return result;
      },
      20_000
    );

    const labels = completionList.items.map((item) => String(item.label));
    assert.ok(
      labels.includes('mockComplete'),
      `expected completion list to include mockComplete, got [${labels.join(', ')}]`
    );
  });

  test('hover provider returns markdown docs with liyana code fences', async () => {
    const hovers = await waitFor(
      'hover response',
      async () => {
        const result = await vscode.commands.executeCommand<vscode.Hover[]>(
          'vscode.executeHoverProvider',
          mainUri,
          new vscode.Position(7, 17)
        );
        if (!result || result.length === 0) {
          return undefined;
        }
        return result;
      },
      20_000
    );

    const hoverText = hovers
      .flatMap((hover) => hover.contents)
      .map((content) => {
        if (content instanceof vscode.MarkdownString) {
          return content.value;
        }
        if (typeof content === 'string') {
          return content;
        }
        const marked = content as { value?: string };
        return typeof marked.value === 'string' ? marked.value : '';
      })
      .join('\n');
    assert.ok(hoverText.includes('mockComplete'));
    assert.ok(hoverText.includes('```liyana'));
  });

  test('diagnostics appear for invalid code', async () => {
    const invalidDocument = await vscode.workspace.openTextDocument(invalidUri);
    await vscode.window.showTextDocument(invalidDocument);

    const diagnostics = await waitFor(
      'mock diagnostics',
      async () => {
        const entries = vscode.languages.getDiagnostics(invalidUri);
        if (entries.length === 0) {
          return undefined;
        }
        return entries;
      },
      20_000
    );

    assert.ok(
      diagnostics.some((entry) => entry.message.includes('mock parse error')),
      'expected diagnostics to include mock parse error marker'
    );
  });

  test('Restart Language Server command restarts successfully', async () => {
    await vscode.commands.executeCommand('liyana.restartLanguageServer');

    const completionList = await waitFor(
      'completion after restart',
      async () => {
        const result = await vscode.commands.executeCommand<vscode.CompletionList>(
          'vscode.executeCompletionItemProvider',
          mainUri,
          new vscode.Position(0, 0)
        );
        if (!result || result.items.length === 0) {
          return undefined;
        }
        return result;
      },
      20_000
    );

    const labels = completionList.items.map((item) => String(item.label));
    assert.ok(
      labels.includes('mockComplete'),
      `expected completion list after restart to include mockComplete, got [${labels.join(', ')}]`
    );
  });

  test('changing server settings triggers automatic language server restart', async () => {
    const config = vscode.workspace.getConfiguration('liyana');

    await config.update('server.path', '/definitely/missing/liyana', vscode.ConfigurationTarget.Global);
    await waitFor(
      'completion to stop exposing mock LSP entries after invalid server.path',
      async () => {
        const labels = await fetchCompletionLabels(mainUri);
        return labels.includes('mockComplete') ? undefined : true;
      },
      20_000
    );

    await config.update('server.path', 'node', vscode.ConfigurationTarget.Global);
    await waitFor(
      'completion to recover after restoring valid server.path',
      async () => {
        const labels = await fetchCompletionLabels(mainUri);
        return labels.includes('mockComplete') ? labels : undefined;
      },
      20_000
    );
  });

  test('a file with the ending .aic has its former language and the same server', async () => {
    const formerUri = vscode.Uri.file(path.join(workspaceRoot, 'former.aic'));
    const document = await vscode.workspace.openTextDocument(formerUri);
    assert.equal(document.languageId, 'aic');
    await waitFor('completion in a .aic file', async () => {
      const labels = await fetchCompletionLabels(formerUri);
      return labels.includes('mockComplete') ? labels : undefined;
    });
  });

  test('a setting with the former name counts until the new one is there', async () => {
    const expectOwnership = (isOn: boolean) =>
      waitFor(`hover.ownership ${isOn} in the server`, async () => {
        const settings = JSON.parse((await settingsOfServer(mainUri)) ?? '{}');
        // An older server reads the former name.
        const values = ['liyana', 'aic'].map((name) => settings[name]?.hover?.ownership);
        return values.every((value) => value === isOn) ? true : undefined;
      });
    const former = vscode.workspace.getConfiguration('aic');
    const present = vscode.workspace.getConfiguration('liyana');
    const everywhere = vscode.ConfigurationTarget.Global;
    await expectOwnership(false);
    try {
      await former.update('hover.ownership', true, everywhere);
      await expectOwnership(true);
      await present.update('hover.ownership', false, everywhere);
      await expectOwnership(false);
    } finally {
      await former.update('hover.ownership', undefined, everywhere);
      await present.update('hover.ownership', undefined, everywhere);
    }
  });

  test('the server is found with its former name when there is no other one', async function () {
    if (process.platform === 'win32') {
      this.skip();
    }
    const config = vscode.workspace.getConfiguration('liyana');
    const everywhere = vscode.ConfigurationTarget.Global;
    const server = config.get<string[]>('server.args', [])[0];
    const folder = fs.mkdtempSync(path.join(os.tmpdir(), 'liyana-extension-'));
    const program = `#!/bin/sh\nELECTRON_RUN_AS_NODE=1 exec '${process.execPath}' '${server}'\n`;
    fs.writeFileSync(path.join(folder, 'aic'), program, { mode: 0o755 });
    const { PATH, SHELL } = process.env;
    try {
      process.env.PATH = folder;
      process.env.SHELL = '/missing';
      await config.update('server.path', undefined, everywhere);
      await vscode.commands.executeCommand('liyana.restartLanguageServer');
      const labels = await fetchCompletionLabels(mainUri);
      assert.ok(labels.includes('mockComplete'), labels.join(', '));
    } finally {
      process.env.PATH = PATH;
      process.env.SHELL = SHELL;
      await config.update('server.path', 'node', everywhere);
      fs.rmSync(folder, { recursive: true });
    }
    await vscode.commands.executeCommand('liyana.restartLanguageServer');
  });

  test('each former setting, command and language has a new one', async () => {
    const { contributes } = extension.packageJSON as {
      contributes: {
        configuration: { properties: Record<string, { markdownDeprecationMessage?: string }> };
        commands: Array<{ command: string }>;
        breakpoints: Array<{ language: string }>;
      };
    };
    const { properties } = contributes.configuration;
    const names = (prefix: string) =>
      Object.keys(properties)
        .filter((name) => name.startsWith(prefix))
        .map((name) => name.slice(prefix.length));
    assert.deepEqual(names('aic.'), names('liyana.'));
    for (const [name, property] of Object.entries(properties)) {
      const message = property.markdownDeprecationMessage;
      const expected = name.startsWith('aic.') ? `#${name.replace('aic.', 'liyana.')}#` : undefined;
      assert.equal(message?.match(/#[^#`]+#/)?.[0], expected, name);
    }
    const registered = await vscode.commands.getCommands(true);
    for (const { command } of contributes.commands) {
      assert.ok(command.startsWith('liyana.'), command);
      assert.ok(registered.includes(command), command);
      assert.ok(registered.includes(command.replace('liyana.', 'aic.')), command);
    }
    assert.deepEqual(contributes.breakpoints.map((it) => it.language), ['liyana', 'aic']);
  });

  test('debugger contribution and launch command are registered', async () => {
    const packageJson = extension.packageJSON as {
      contributes?: {
        debuggers?: Array<{ type?: string }>;
        commands?: Array<{ command?: string }>;
      };
    };
    const debuggerTypes = (packageJson.contributes?.debuggers ?? []).map((entry) => entry.type);
    assert.ok(
      debuggerTypes.includes('liyana') && debuggerTypes.includes('aic'),
      `expected contributes.debuggers to include liyana and aic, got [${debuggerTypes.join(', ')}]`
    );

    const commandIds = (packageJson.contributes?.commands ?? []).map((entry) => entry.command);
    assert.ok(
      commandIds.includes('liyana.debug.createLaunchJson'),
      'expected liyana.debug.createLaunchJson command contribution to be present'
    );
  });

  test('language contribution defines packaged file icons for .liy', async () => {
    const packageJson = extension.packageJSON as {
      contributes?: {
        languages?: Array<{
          id?: string;
          icon?: {
            light?: string;
            dark?: string;
          };
        }>;
      };
    };

    const language = (packageJson.contributes?.languages ?? []).find((entry) => entry.id === 'liyana');
    assert.ok(language, 'expected contributes.languages to include liyana');

    const lightIcon = language?.icon?.light;
    const darkIcon = language?.icon?.dark;
    assert.ok(
      typeof lightIcon === 'string' && lightIcon.length > 0,
      'expected liyana language contribution to define icon.light'
    );
    assert.ok(
      typeof darkIcon === 'string' && darkIcon.length > 0,
      'expected liyana language contribution to define icon.dark'
    );

    const lightIconPath = path.join(extension.extensionPath, String(lightIcon));
    const darkIconPath = path.join(extension.extensionPath, String(darkIcon));
    assert.ok(fs.existsSync(lightIconPath), `expected light icon asset to exist: ${lightIconPath}`);
    assert.ok(fs.existsSync(darkIconPath), `expected dark icon asset to exist: ${darkIconPath}`);
  });

  test('Create launch.json command writes default Liyana debug config', async () => {
    const launchDir = path.join(workspaceRoot, '.vscode');
    const launchPath = path.join(launchDir, 'launch.json');
    if (fs.existsSync(launchPath)) {
      fs.unlinkSync(launchPath);
    }
    if (fs.existsSync(launchDir) && fs.readdirSync(launchDir).length === 0) {
      fs.rmdirSync(launchDir);
    }

    await vscode.commands.executeCommand('liyana.debug.createLaunchJson');

    const launchJson = await waitFor(
      'launch.json generation',
      async () => {
        if (!fs.existsSync(launchPath)) {
          return undefined;
        }
        const raw = fs.readFileSync(launchPath, 'utf8');
        const parsed = JSON.parse(raw) as {
          version?: string;
          configurations?: Array<Record<string, unknown>>;
        };
        if (!Array.isArray(parsed.configurations) || parsed.configurations.length === 0) {
          return undefined;
        }
        return parsed;
      },
      20_000
    );

    assert.equal(launchJson.version, '0.2.0');
    const config = (launchJson.configurations ?? []).find(
      (entry) =>
        entry.type === 'liyana' &&
        entry.request === 'launch' &&
        entry.name === 'Debug Liyana'
    );
    assert.ok(config, 'expected launch.json to include Debug Liyana configuration');
    assert.equal(config?.program, '${workspaceFolder}/src/main.liy');
    assert.deepEqual(config?.args, []);

    // A configuration from before stays, and it gets no second one next to it.
    const former = { type: 'aic', request: 'launch', name: 'Debug AICore', program: 'main.aic' };
    const text = JSON.stringify({ version: '0.2.0', configurations: [former] });
    fs.writeFileSync(launchPath, text);
    await vscode.commands.executeCommand('aic.debug.createLaunchJson');
    const kept = JSON.parse(fs.readFileSync(launchPath, 'utf8'));
    assert.deepEqual(kept.configurations, [former]);
  });

  test('a new launch.json has the main file that is there', async () => {
    const launchPath = path.join(workspaceRoot, '.vscode', 'launch.json');
    const sources = path.join(workspaceRoot, 'src');
    fs.rmSync(launchPath, { force: true });
    fs.mkdirSync(sources);
    try {
      fs.writeFileSync(path.join(sources, 'main.aic'), 'fn main() -> Int { 0 }\n');
      await vscode.commands.executeCommand('liyana.debug.createLaunchJson');
      const launch = JSON.parse(fs.readFileSync(launchPath, 'utf8'));
      assert.equal(launch.configurations[0].program, '${workspaceFolder}/src/main.aic');
    } finally {
      fs.rmSync(sources, { recursive: true });
    }
  });

  test('TextMate grammar keeps keyword rules for Liyana syntax highlighting', async () => {
    const grammarPath = path.join(extension.extensionPath, 'syntaxes', 'liyana.tmLanguage.json');
    assert.ok(fs.existsSync(grammarPath), `missing grammar file: ${grammarPath}`);

    const grammarRaw = fs.readFileSync(grammarPath, 'utf8');
    const grammar = JSON.parse(grammarRaw) as {
      scopeName?: string;
      repository?: {
        keywords?: {
          patterns?: Array<{ name?: string; match?: string }>;
        };
        attribute?: { name?: string; begin?: string; end?: string };
        char?: { name?: string; match?: string };
        ['template-string']?: { name?: string; begin?: string; end?: string };
      };
    };

    assert.equal(grammar.scopeName, 'source.liyana');

    const keywordPatterns = grammar.repository?.keywords?.patterns ?? [];
    const controlKeywords = keywordPatterns.find((entry) => entry.name === 'keyword.control.liyana');
    const storageKeywords = keywordPatterns.find((entry) => entry.name === 'storage.type.liyana');

    assert.ok(
      controlKeywords?.match?.includes('if'),
      'keyword.control.liyana pattern must include control-flow keyword coverage'
    );
    assert.ok(
      storageKeywords?.match?.includes('fn'),
      'storage.type.liyana pattern must include fn keyword coverage'
    );
    assert.ok(
      storageKeywords?.match?.includes('struct'),
      'storage.type.liyana pattern must include struct keyword coverage'
    );
    assert.ok(
      controlKeywords?.match?.includes('capabilities'),
      'keyword.control.liyana pattern must include capabilities keyword coverage'
    );
    assert.ok(
      controlKeywords?.match?.includes('pub'),
      'keyword.control.liyana pattern must include visibility keyword coverage'
    );
    assert.ok(
      storageKeywords?.match?.includes('intrinsic'),
      'storage.type.liyana pattern must include intrinsic keyword coverage'
    );
    assert.equal(grammar.repository?.attribute?.name, 'meta.annotation.liyana');
    assert.equal(grammar.repository?.attribute?.begin, '#\\[');
    assert.equal(grammar.repository?.attribute?.end, '\\]');
    assert.equal(grammar.repository?.char?.name, 'constant.character.liyana');
    assert.equal(grammar.repository?.['template-string']?.name, 'string.interpolated.liyana');
  });
});
