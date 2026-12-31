import * as assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import * as fs from 'node:fs';
import * as path from 'node:path';
import * as vscode from 'vscode';

/**
 * The extension with a real compiler, in a project that `runTest.ts` writes. It runs only with
 * `LIYANA_TEST_COMPILER=<path of liyana> npm test`.
 */
suite('Liyana extension with the compiler', () => {
  const compiler = process.env.LIYANA_TEST_COMPILER ?? '';
  const everywhere = vscode.ConfigurationTarget.Global;
  let folder: vscode.WorkspaceFolder;
  let main: vscode.TextDocument;

  const uriOf = (file: string) => vscode.Uri.joinPath(folder.uri, file);
  const placeOf = (document: vscode.TextDocument, text: string) => {
    const at = document.getText().indexOf(text);
    assert.ok(at >= 0, `${text} is not in ${document.fileName}`);
    return document.positionAt(at);
  };

  async function until<T>(what: string, probe: () => Promise<T | undefined>): Promise<T> {
    const end = Date.now() + 40_000;
    while (Date.now() < end) {
      const found = await probe();
      if (found !== undefined) {
        return found;
      }
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
    throw new Error(`no ${what} after 40 s`);
  }

  async function replace(document: vscode.TextDocument, from: string, to: string): Promise<void> {
    const edit = new vscode.WorkspaceEdit();
    const start = placeOf(document, from);
    const end = document.positionAt(document.offsetAt(start) + from.length);
    edit.replace(document.uri, new vscode.Range(start, end), to);
    assert.ok(await vscode.workspace.applyEdit(edit));
    assert.ok(await document.save());
  }

  const codesOf = (document: vscode.TextDocument) =>
    vscode.languages.getDiagnostics(document.uri).map((it) => {
      const code = typeof it.code === 'object' ? it.code.value : it.code;
      return String(code);
    });

  suiteSetup(async () => {
    const [first] = vscode.workspace.workspaceFolders ?? [];
    folder = first;
    const config = vscode.workspace.getConfiguration('liyana');
    await config.update('server.path', compiler, everywhere);
    main = await vscode.workspace.openTextDocument(uriOf('src/main.liy'));
    await vscode.window.showTextDocument(main);
    await vscode.extensions.getExtension('keaz.aic-language-tools')?.activate();
  });

  test('a .liy file has its colors', async () => {
    assert.equal(main.languageId, 'liyana');
    type Token = { c: string; t: string };
    const tokens = await vscode.commands.executeCommand<Token[]>(
      '_workbench.captureSyntaxTokens',
      main.uri
    );
    const word = tokens.find((token) => token.c.trim() === 'fn');
    assert.ok(word?.t.startsWith('source.liyana ') && word.t.includes('storage.type'), word?.t);
    const semantic = await until('semantic tokens', async () => {
      const found = await vscode.commands.executeCommand<vscode.SemanticTokens | undefined>(
        'vscode.provideDocumentSemanticTokens',
        main.uri
      );
      return found && found.data.length > 0 ? found : undefined;
    });
    assert.ok(semantic.data.length > 0);
  });

  test('a definition is in the other file of the project', async () => {
    const found = await until('definition', async () => {
      const places = await vscode.commands.executeCommand<(vscode.Location | vscode.LocationLink)[]>(
        'vscode.executeDefinitionProvider',
        main.uri,
        placeOf(main, 'double(')
      );
      return places.length > 0 ? places : undefined;
    });
    const [place] = found;
    const uri = place instanceof vscode.Location ? place.uri : place.targetUri;
    assert.ok(uri.path.endsWith('/src/shop/stock.liy'), uri.path);
  });

  test('a document gets the format of the compiler', async () => {
    const text = main.getText();
    await replace(main, 'let twice = ', 'let   twice   =   ');
    const edits = await vscode.commands.executeCommand<vscode.TextEdit[]>(
      'vscode.executeFormatDocumentProvider',
      main.uri,
      { tabSize: 4, insertSpaces: true }
    );
    const edit = new vscode.WorkspaceEdit();
    edit.set(main.uri, edits);
    assert.ok(await vscode.workspace.applyEdit(edit));
    assert.equal(main.getText(), text);
    assert.ok(await main.save());
  });

  test('a module with a new name gives errors until its uses have it', async () => {
    await replace(main, 'shop.stock', 'shop.goods');
    await until('error for a module that is not there', async () =>
      codesOf(main).includes('E2100') ? true : undefined
    );
    await vscode.workspace.fs.rename(uriOf('src/shop/stock.liy'), uriOf('src/shop/goods.liy'));
    const goods = await vscode.workspace.openTextDocument(uriOf('src/shop/goods.liy'));
    await replace(goods, 'module shop.stock;', 'module shop.goods;');
    await replace(main, 'stock.double(', 'goods.double(');
    await until('end of the errors', async () => (codesOf(main).length === 0 ? true : undefined));
    const checked = spawnSync(compiler, ['check', '.'], { cwd: folder.uri.fsPath, encoding: 'utf8' });
    assert.equal(checked.status, 0, checked.stdout + checked.stderr);
  });

  for (const [type, file] of [
    ['liyana', 'src/main.liy'],
    ['aic', 'former.aic'],
  ]) {
    test(`the debugger of the type ${type} stops at a breakpoint in ${file}`, async () => {
      type Message = { type: string; event?: string; body?: { reason?: string; threadId?: number } };
      const stops: Message[] = [];
      const tracker = vscode.debug.registerDebugAdapterTrackerFactory(type, {
        createDebugAdapterTracker: () => ({
          onDidSendMessage: (message: Message) => {
            if (message.type === 'event' && message.event === 'stopped') {
              stops.push(message);
            }
          },
        }),
      });
      const source = await vscode.workspace.openTextDocument(uriOf(file));
      const place = new vscode.Location(source.uri, placeOf(source, 'twice + 1'));
      const breakpoint = new vscode.SourceBreakpoint(place);
      vscode.debug.addBreakpoints([breakpoint]);
      try {
        const program = `\${workspaceFolder}/${file}`;
        const request = { type, request: 'launch', name: 'Test', program };
        assert.ok(await vscode.debug.startDebugging(folder, request));
        const stop = await until('stop at the breakpoint', async () =>
          stops.find((it) => it.body?.reason === 'breakpoint')
        );
        const session = vscode.debug.activeDebugSession;
        assert.ok(session);
        const { stackFrames } = await session.customRequest('stackTrace', {
          threadId: stop.body?.threadId,
          levels: 1,
        });
        const [frame] = stackFrames;
        assert.equal(path.basename(frame.source.path), path.basename(file));
        assert.equal(frame.line, place.range.start.line + 1);
        const { scopes } = await session.customRequest('scopes', { frameId: frame.id });
        const { variables } = await session.customRequest('variables', {
          variablesReference: scopes[0].variablesReference,
        });
        const twice = variables.find((it: { name: string }) => it.name === 'twice');
        assert.equal(twice?.value, '42');
        assert.ok(!fs.existsSync(path.join(folder.uri.fsPath, '.aic-cache')));
      } finally {
        await vscode.debug.stopDebugging();
        vscode.debug.removeBreakpoints([breakpoint]);
        tracker.dispose();
      }
    });
  }
});
