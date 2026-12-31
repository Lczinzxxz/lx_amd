// SPDX-License-Identifier: GPL-3.0-or-later
using System;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using System.Text.RegularExpressions;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Win32;

internal static class Instalador
{
    private const string Launcher = "LX AMD.exe";
    private const string Marker = "lx-amd.version";
    private const string PayloadMarker = "lx-amd.payload.sha256";
    private const string RegistryPath = @"Software\LX AMD\Wing";
    private const string TransactionName = ".lx-amd-em-andamento";
    private static readonly string[] RuntimeFiles = {
        Launcher, "msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll", "SDL3.dll",
        "LICENSE.txt", "CREDITS.txt", "KEYBINDS.txt", "LEIA-ME.md", "config.toml", "gui.json", PayloadMarker
    };
    private static readonly string[] GraphicsComponents = { "fsr4", "mesa-inst", "rr", "xefg", "xess", "lx-ngx" };

    [STAThread]
    private static int Main(string[] args)
    {
        string reopen = null;
        try
        {
            if (args.Length == 3 && args[0] == "--atualizar-e-abrir")
            {
                var local = Path.GetFullPath(args[1]);
                int parent;
                if (!Int32.TryParse(args[2], out parent) || parent <= 0)
                    throw new ArgumentException("Identificação do launcher inválida.");
                WaitForLauncher(local, parent);
                reopen = local;
                Install(local);
                RememberAndOpen(local);
                return 0;
            }

            if (args.Length == 2 && args[0] == "--instalar")
            {
                Install(Path.GetFullPath(args[1]));
                return 0;
            }

            if (args.Length != 0)
                throw new ArgumentException("Use o instalador sem argumentos ou passe --instalar Pasta.");

            var folder = Locate();
            Application.EnableVisualStyles();
            using (var dialog = new Form {
                Text = "LX AMD " + Package.Version, Width = 410, Height = 130,
                FormBorderStyle = FormBorderStyle.FixedDialog, MaximizeBox = false, MinimizeBox = false,
                ControlBox = false, StartPosition = FormStartPosition.CenterScreen,
                Icon = System.Drawing.Icon.ExtractAssociatedIcon(Assembly.GetExecutingAssembly().Location)
            })
            {
                dialog.Controls.Add(new Label {
                    Text = "Preparando o launcher e os componentes gráficos…",
                    AutoSize = true, Left = 20, Top = 16
                });
                dialog.Controls.Add(new ProgressBar {
                    Left = 20, Top = 45, Width = 348, Height = 18, Style = ProgressBarStyle.Marquee
                });
                Exception failure = null;
                dialog.Shown += async delegate {
                    try { await Task.Run(() => Install(folder)); }
                    catch (Exception error) { failure = error; }
                    finally { dialog.Close(); }
                };
                Application.Run(dialog);
                if (failure != null) throw failure;
            }

            RememberAndOpen(folder);
            return 0;
        }
        catch (Exception error)
        {
            if (args.Length == 0 || args[0] == "--atualizar-e-abrir")
                MessageBox.Show(error.Message, "LX AMD", MessageBoxButtons.OK, MessageBoxIcon.Error);
            else
                Console.Error.WriteLine(error.Message);
            if (reopen != null && File.Exists(Path.Combine(reopen, Marker))
                && File.Exists(Path.Combine(reopen, Launcher)))
            {
                try { RememberAndOpen(reopen); }
                catch (Exception restartError) {
                    MessageBox.Show(restartError.Message, "LX AMD", MessageBoxButtons.OK, MessageBoxIcon.Error);
                }
            }
            return 1;
        }
    }

    private static void WaitForLauncher(string folder, int id)
    {
        Process process;
        try { process = Process.GetProcessById(id); }
        catch (ArgumentException) { return; }
        using (process)
        {
            if (process.HasExited) return;
            string executable;
            try { executable = process.MainModule.FileName; }
            catch (InvalidOperationException) { if (process.HasExited) return; throw; }
            catch (System.ComponentModel.Win32Exception) { if (process.HasExited) return; throw; }
            if (!executable.Equals(Path.Combine(folder, Launcher), StringComparison.OrdinalIgnoreCase))
                return;
            if (!process.WaitForExit(45000))
                throw new IOException("O LX AMD ainda está aberto. Feche o launcher e tente atualizar novamente.");
        }
    }

    private static void RememberAndOpen(string folder)
    {
        using (var key = Registry.CurrentUser.CreateSubKey(RegistryPath))
            key.SetValue("Local", folder);
        Process.Start(new ProcessStartInfo(Path.Combine(folder, Launcher)) {
            UseShellExecute = true, WorkingDirectory = folder
        });
    }

    private static string Locate()
    {
        using (var key = Registry.CurrentUser.OpenSubKey(RegistryPath))
        {
            var location = key == null ? null : key.GetValue("Local") as string;
            if (!String.IsNullOrWhiteSpace(location) && Path.IsPathRooted(location)
                && File.Exists(Path.Combine(location, Marker)))
                return Path.GetFullPath(location);
        }
        return Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "LX AMD");
    }

    private static void Install(string folder)
    {
        var basePath = Path.GetPathRoot(folder);
        if (folder.TrimEnd('\\').Equals(basePath.TrimEnd('\\'), StringComparison.OrdinalIgnoreCase))
            throw new IOException("Escolha uma pasta para o LX AMD.");
        for (var ancestor = new DirectoryInfo(folder); ancestor != null; ancestor = ancestor.Parent)
            RefuseLink(ancestor.FullName);

        Directory.CreateDirectory(folder);
        var mutex = Path.Combine(folder, ".lx-amd.instalacao.lock");
        RefuseLink(mutex);
        using (new FileStream(mutex, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None))
        {
            var transaction = Path.Combine(folder, TransactionName);
            FinishOrRestore(folder, transaction);
            var marker = Path.Combine(folder, Marker);
            RefuseLink(marker);
            Version current;
            if (File.Exists(marker) && Version.TryParse(File.ReadAllText(marker).Trim(), out current))
            {
                if (current > new Version(Package.Version))
                    throw new IOException("A pasta já tem uma edição mais recente do LX AMD.");
                var payload = Path.Combine(folder, PayloadMarker);
                RefuseLink(payload);
                if (current == new Version(Package.Version) && File.Exists(Path.Combine(folder, Launcher))
                    && File.Exists(payload) && File.ReadAllText(payload).Trim()
                        .Equals(Package.PayloadSha256, StringComparison.OrdinalIgnoreCase))
                {
                    ReserveMenuHotkey(folder);
                    SeedMenuDefault(folder);
                    return;
                }
            }

            var knownDestination = File.Exists(marker)
                || Directory.EnumerateFileSystemEntries(folder).All(path => path == mutex);
            if (!knownDestination)
                throw new IOException("Esse local já tem outros arquivos. Escolha uma pasta própria para o LX AMD.");

            RefuseLink(Path.Combine(folder, "deps"));
            RefuseLink(Path.Combine(folder, "retorno"));
            Directory.CreateDirectory(transaction);
            File.WriteAllText(Path.Combine(transaction, "owner"), Marker);
            var next = Path.Combine(transaction, "next");
            var previous = Path.Combine(transaction, "previous");
            Directory.CreateDirectory(next);
            Directory.CreateDirectory(previous);
            try
            {
                Extract(next);
                File.WriteAllText(Path.Combine(next, Marker), Package.Version);
                File.WriteAllText(Path.Combine(next, PayloadMarker), Package.PayloadSha256);
                var items = RuntimeFiles.Concat(new[] { "built-in" })
                    .Concat(GraphicsComponents.Select(component => "deps/" + component))
                    .Where(item => Exists(Path.Combine(next, item)))
                    .Where(item => (item != "config.toml" && item != "gui.json")
                        || !Exists(Path.Combine(folder, item)))
                    .Concat(new[] { Marker }).ToArray();
                foreach (var item in items) RefuseLink(Path.Combine(folder, item));

                var plan = Path.Combine(transaction, "plan");
                File.WriteAllLines(plan + ".tmp", items);
                File.Move(plan + ".tmp", plan);
                foreach (var item in items)
                {
                    var installed = Path.Combine(folder, item);
                    if (Exists(installed)) Move(installed, Path.Combine(previous, item));
                    Move(Path.Combine(next, item), installed);
                }
                File.WriteAllText(Path.Combine(transaction, "complete"), Package.Version);
            }
            catch
            {
                FinishOrRestore(folder, transaction);
                throw;
            }
            FinishOrRestore(folder, transaction);
            ReserveMenuHotkey(folder);
            SeedMenuDefault(folder);
        }
    }

    private static void ReserveMenuHotkey(string folder)
    {
        // The supplied wardrobe mod consumes its default F5 before the LX Menu sees it.
        const string action = "villain-wear:toggle_studio";
        const string header = "[actions.\"" + action + "\"]";
        const string binding = "key = \"F7\"";

        var mods = Path.Combine(folder, "mods");
        var state = Path.Combine(mods, ".pengvin");
        var path = Path.Combine(state, "hotkeys.toml");
        RefuseLink(mods);
        RefuseLink(state);
        RefuseLink(path);

        var existing = File.Exists(path);
        var config = existing ? File.ReadAllText(path) : "";
        string updated;
        var section = Regex.Match(config, @"(?ms)^[ \t]*" + Regex.Escape(header)
            + @"[ \t]*(?:#[^\r\n]*)?\r?\n(?<body>.*?)(?=^[ \t]*\[|\z)");
        if (section.Success)
        {
            var body = section.Groups["body"];
            var key = Regex.Match(body.Value, @"(?m)^[ \t]*key[ \t]*=[ \t]*(?<value>[^#\r\n]+)");
            if (!key.Success)
                updated = config.Insert(body.Index, binding + Environment.NewLine);
            else
            {
                var value = key.Groups["value"];
                var assigned = value.Value.Trim();
                if (assigned != "\"F5\"" && assigned != "'F5'") return;
                updated = config.Remove(body.Index + value.Index, assigned.Length)
                    .Insert(body.Index + value.Index, "\"F7\"");
            }
        }
        else
        {
            if (config.Contains(action) || Regex.IsMatch(config, @"(?m)^[ \t]*actions[ \t]*="))
                return;
            var first = config.Length == 0 ? "" : config.TrimEnd() + Environment.NewLine + Environment.NewLine;
            updated = first + header + Environment.NewLine + binding + Environment.NewLine;
        }

        WriteModSettings(path, existing, updated);
    }

    private static void SeedMenuDefault(string folder)
    {
        var mods = Path.Combine(folder, "mods");
        var state = Path.Combine(mods, ".pengvin");
        var path = Path.Combine(state, "state.toml");
        RefuseLink(mods);
        RefuseLink(state);
        RefuseLink(path);

        var existing = File.Exists(path);
        var config = existing ? File.ReadAllText(path) : "";
        var section = Regex.Match(config, @"(?ms)^[ \t]*\[enabled\][ \t]*(?:#[^\r\n]*)?\r?\n(?<body>.*?)(?=^[ \t]*\[|\z)");
        const string defaultValue = "lx-menu = false";
        string updated;
        if (section.Success)
        {
            var body = section.Groups["body"];
            if (Regex.IsMatch(body.Value, @"(?m)^[ \t]*(?:lx-menu|""lx-menu""|'lx-menu')[ \t]*=")) return;
            updated = config.Insert(body.Index, defaultValue + Environment.NewLine);
        }
        else
        {
            if (Regex.IsMatch(config, @"(?m)^[ \t]*enabled[ \t]*=")) return;
            var first = config.Length == 0 ? "" : config.TrimEnd() + Environment.NewLine + Environment.NewLine;
            updated = first + "[enabled]" + Environment.NewLine + defaultValue + Environment.NewLine;
        }
        WriteModSettings(path, existing, updated);
    }

    private static void WriteModSettings(string path, bool existing, string updated)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path));
        var temporary = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            File.WriteAllText(temporary, updated);
            if (existing) File.Replace(temporary, path, null);
            else File.Move(temporary, path);
        }
        finally
        {
            if (File.Exists(temporary)) File.Delete(temporary);
        }
    }

    private static void Extract(string next)
    {
        using (var archive = Assembly.GetExecutingAssembly().GetManifestResourceStream("lx_amd.zip"))
        using (var sha = SHA256.Create())
        {
            if (archive == null || !BitConverter.ToString(sha.ComputeHash(archive)).Replace("-", "")
                .Equals(Package.PayloadSha256, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("O pacote está incompleto. Baixe o instalador novamente.");

            archive.Position = 0;
            using (var zip = new ZipArchive(archive, ZipArchiveMode.Read, true))
            {
                foreach (var entry in zip.Entries)
                {
                    var parts = entry.FullName.Replace('\\', '/').TrimEnd('/').Split('/');
                    if (!AllowedEntry(parts) || parts.Any(InvalidSegment))
                        throw new InvalidDataException("Arquivo fora da estrutura do LX AMD.");
                    var path = Path.Combine(next, Path.Combine(parts));
                    if (String.IsNullOrEmpty(entry.Name))
                        Directory.CreateDirectory(path);
                    else
                    {
                        Directory.CreateDirectory(Path.GetDirectoryName(path));
                        using (var input = entry.Open())
                        using (var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write))
                            input.CopyTo(output);
                    }
                }
            }
        }
        if (!File.Exists(Path.Combine(next, Launcher)))
            throw new InvalidDataException("O pacote não contém o launcher.");
    }

    private static bool InvalidSegment(string part)
    {
        var basename = part.Split('.')[0].ToUpperInvariant();
        var device = basename == "CON" || basename == "AUX" || basename == "PRN" || basename == "NUL"
            || (basename.Length == 4 && Char.IsDigit(basename[3])
                && (basename.StartsWith("COM") || basename.StartsWith("LPT")));
        return part.Length == 0 || part == "." || part == ".." || part.EndsWith(".")
            || part.EndsWith(" ") || part.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0 || device;
    }

    private static bool AllowedEntry(string[] parts)
    {
        return (parts.Length == 1 && RuntimeFiles.Contains(parts[0]))
            || parts[0] == "built-in"
            || (parts[0] == "deps" && (parts.Length == 1 || GraphicsComponents.Contains(parts[1])));
    }

    private static void FinishOrRestore(string folder, string transaction)
    {
        if (!Directory.Exists(transaction)) return;
        RefuseLink(transaction);
        var owner = Path.Combine(transaction, "owner");
        RefuseLink(owner);
        if (!File.Exists(owner) || File.ReadAllText(owner) != Marker)
            throw new IOException("A pasta de atualização não é reconhecida.");

        var next = Path.Combine(transaction, "next");
        var previous = Path.Combine(transaction, "previous");
        RefuseLink(next);
        RefuseLink(previous);
        RefuseLink(Path.Combine(folder, "deps"));
        var plan = Path.Combine(transaction, "plan");
        if (File.Exists(Path.Combine(transaction, "complete")))
        {
            if (Directory.Exists(previous) && Directory.EnumerateFileSystemEntries(previous).Any())
            {
                var backups = Path.Combine(folder, "retorno");
                RefuseLink(backups);
                Move(previous, Path.Combine(backups, DateTime.Now.ToString("yyyyMMdd-HHmmss") + "-"
                    + Guid.NewGuid().ToString("N").Substring(0, 8)));
            }
        }
        else if (File.Exists(plan))
        {
            RefuseLink(plan);
            var items = File.ReadAllLines(plan);
            if (items.Any(item => item != Marker && item != "built-in" && !RuntimeFiles.Contains(item)
                && !GraphicsComponents.Any(component => item == "deps/" + component)))
                throw new InvalidDataException("A lista de recuperação do LX AMD está inválida.");
            foreach (var item in items.Reverse())
            {
                var newFile = Path.Combine(next, item);
                var installed = Path.Combine(folder, item);
                var backup = Path.Combine(previous, item);
                RefuseLink(installed);
                RefuseLink(backup);
                if (!Exists(newFile) && Exists(installed)) Move(installed, newFile);
                if (Exists(backup)) Move(backup, installed);
            }
        }

        RefuseTreeLinks(transaction);
        Directory.Delete(transaction, true);
    }

    private static bool Exists(string path)
    {
        return File.Exists(path) || Directory.Exists(path);
    }

    private static void Move(string from, string to)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(to));
        if (Directory.Exists(from)) Directory.Move(from, to);
        else File.Move(from, to);
    }

    private static void RefuseTreeLinks(string directory)
    {
        foreach (var path in Directory.EnumerateFileSystemEntries(directory))
        {
            RefuseLink(path);
            if (Directory.Exists(path)) RefuseTreeLinks(path);
        }
    }

    private static void RefuseLink(string path)
    {
        try
        {
            if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0)
                throw new IOException("A pasta do instalador contém um redirecionamento: " + path);
        }
        catch (FileNotFoundException) { }
        catch (DirectoryNotFoundException) { }
    }
}
