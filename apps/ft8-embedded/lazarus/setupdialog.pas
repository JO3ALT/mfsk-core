unit SetupDialog;
{$mode objfpc}{$H+}
interface
uses Classes, Forms, SysUtils;

type
  { Notes apply at once; any other change needs a server restart. }
  TSetupChange = (scNone, scNotes, scServer);

function EditServerSetup(Owner: TComponent; Values: TStrings): TSetupChange;
function SetupHex(const Bytes: RawByteString): string;
function SetupUnhex(const Hex: string): RawByteString;

implementation
uses Controls, StdCtrls, ExtCtrls, Spin;

const
  CheckKeys: array[0..7] of string = (
    'cq_grid', 'reply_grid', 'send_rrr', 'strict_cq_scope', 'single_shot',
    'answer_worked', 'treat_73_as_cq', 'halt_if_peer_answers_other');
  CheckLabels: array[0..7] of string = (
    'Include grid in CQ', 'Include grid in first reply (Tx1)', 'Use RRR instead of RR73',
    'Match CQ qualifier when searching', 'Stop after one QSO (1QSO)',
    'Allow auto-selection of worked calls', 'Treat RR73 / 73 as CQ',
    'Stop if the other station calls someone else');
  CheckDefaults: array[0..7] of Boolean = (True, False, False, False, True,
    True, False, False);
  LimitKeys: array[0..5] of string = ('max_repeats', 'cq_repeats',
    'answer_cq_repeats', 'answer_call_repeats', 'roger_report_repeats', 'final_repeats');
  LimitLabels: array[0..5] of string = ('Default', 'CQ', 'Reply to CQ',
    'Answer caller', 'Roger + report', 'Acknowledgement / name');
  HexDigits: array[0..15] of Char = '0123456789abcdef';

function SetupHex(const Bytes: RawByteString): string;
var I: Integer; B: Byte;
begin
  SetLength(Result, Length(Bytes) * 2);
  for I := 1 to Length(Bytes) do
  begin
    B := Byte(Bytes[I]);
    Result[2 * I - 1] := HexDigits[B shr 4];
    Result[2 * I] := HexDigits[B and 15];
  end;
end;

function SetupUnhex(const Hex: string): RawByteString;
var I: Integer;
begin
  if Odd(Length(Hex)) then raise Exception.Create('Invalid settings data length');
  SetLength(Result, Length(Hex) div 2);
  for I := 1 to Length(Result) do
    Result[I] := AnsiChar(StrToInt('$' + Copy(Hex, I * 2 - 1, 2)));
end;

function EditServerSetup(Owner: TComponent; Values: TStrings): TSetupChange;
var
  Before: TStringList;
  Dialog: TForm;
  ModeBox, AutoBox, PriorityBox, ScopeBox, SearchBox: TComboBox;
  NameEdit, CallEdit, GridEdit, AntEdit, RigEdit: TEdit;
  Checks: array[0..7] of TCheckBox;
  Limits: array[0..5] of TSpinEdit;
  Button: TButton;
  I: Integer;

  procedure LabelAt(const Text: string; X, Y: Integer);
  var LabelControl: TLabel;
  begin
    LabelControl := TLabel.Create(Dialog);
    LabelControl.Parent := Dialog;
    LabelControl.SetBounds(X, Y, 200, 20);
    LabelControl.Caption := Text;
  end;

  function ConfigValue(const Key, Default: string): string;
  var Index: Integer;
  begin
    Index := Values.IndexOfName(Key);
    if Index < 0 then Exit(Default);
    Result := Values.ValueFromIndex[Index];
  end;

  function Choice(const Caption, Key, Default: string; Y: Integer;
    const Items: array of string; Editable: Boolean = False): TComboBox;
  var Item, Current: string;
  begin
    LabelAt(Caption, 16, Y + 4);
    Result := TComboBox.Create(Dialog);
    Result.Parent := Dialog;
    Result.SetBounds(148, Y, 162, 28);
    for Item in Items do Result.Items.Add(Item);
    Current := ConfigValue(Key, Default);
    if Editable then
      Result.Text := Current
    else
    begin
      Result.Style := csDropDownList;
      Result.ItemIndex := Result.Items.IndexOf(Current);
      if Result.ItemIndex < 0 then Result.ItemIndex := Result.Items.IndexOf(Default);
    end;
  end;

  procedure Put(const Key, Value: string);
  var Index: Integer;
  begin
    Index := Values.IndexOfName(Key);
    if Index < 0 then Values.Add(Key + '=' + Value)
    else Values[Index] := Key + '=' + Value;
  end;

  function NoteEdit(const Key: string; X, EditWidth: Integer): TEdit;
  begin
    Result := TEdit.Create(Dialog);
    Result.Parent := Dialog;
    Result.SetBounds(X, 434, EditWidth, 28);
    Result.MaxLength := 60;
    Result.Text := ConfigValue(Key, '');
  end;

  procedure Collect;
  var I: Integer;
  begin
    Put('call', UpperCase(Trim(CallEdit.Text)));
    Put('grid', UpperCase(Trim(GridEdit.Text)));
    Put('mode', ModeBox.Text);
    Put('name', UpperCase(Trim(NameEdit.Text)));
    Put('auto_seq', AutoBox.Text);
    Put('caller_priority', PriorityBox.Text);
    Put('cq_scope', UpperCase(Trim(ScopeBox.Text)));
    Put('search_cq', SearchBox.Text);
    for I := Low(Checks) to High(Checks) do
      Put(CheckKeys[I], LowerCase(BoolToStr(Checks[I].Checked, True)));
    for I := Low(Limits) to High(Limits) do
      if Limits[I].Value = 0 then Put(LimitKeys[I], '')
      else Put(LimitKeys[I], IntToStr(Limits[I].Value));
    Put('ant', Trim(AntEdit.Text));
    Put('rig', Trim(RigEdit.Text));
  end;

begin
  Result := scNone;
  Before := TStringList.Create;
  Dialog := TForm.CreateNew(Owner, 1);
  try
    Dialog.Caption := 'Setup | Station, CQ and QSO';
    Dialog.BorderStyle := bsDialog;
    Dialog.Position := poMainFormCenter;
    Dialog.ClientWidth := 680;
    Dialog.ClientHeight := 542;
    ModeBox := Choice('Operating mode', 'mode', 'standard', 16, ['standard', 'np']);
    LabelAt('NP name (1–8)', 16, 55);
    NameEdit := TEdit.Create(Dialog);
    NameEdit.Parent := Dialog;
    NameEdit.SetBounds(148, 51, 162, 28);
    NameEdit.MaxLength := 8;
    NameEdit.Text := Values.Values['name'];
    AutoBox := Choice('AutoSeq mode', 'auto_seq', '0', 86, ['0', '1', '2', '3', '6', '7']);
    PriorityBox := Choice('Caller priority', 'caller_priority', 'preset', 121,
      ['preset', 'first', 'last', 'strongest', 'weakest']);
    ScopeBox := Choice('CQ scope', 'cq_scope', '', 156,
      ['', 'DX', 'JA', 'EU', 'NA', 'SA', 'AS', 'AF', 'OC'], True);
    ScopeBox.MaxLength := 4;
    SearchBox := Choice('Search CQ', 'search_cq', '', 191, ['', 'true', 'false']);
    LabelAt('Blank uses the default.', 16, 226);
    LabelAt('Station callsign', 16, 274);
    CallEdit := TEdit.Create(Dialog);
    CallEdit.Parent := Dialog;
    CallEdit.SetBounds(148, 270, 162, 28);
    CallEdit.Text := Values.Values['call'];
    LabelAt('Grid locator (4 or 6)', 328, 274);
    GridEdit := TEdit.Create(Dialog);
    GridEdit.Parent := Dialog;
    GridEdit.SetBounds(478, 270, 110, 28);
    GridEdit.MaxLength := 6;
    GridEdit.Text := Values.Values['grid'];
    for I := Low(Checks) to High(Checks) do
    begin
      Checks[I] := TCheckBox.Create(Dialog);
      Checks[I].Parent := Dialog;
      Checks[I].SetBounds(328, 16 + 28 * I, 339, 26);
      Checks[I].Caption := CheckLabels[I];
      Checks[I].Checked := ConfigValue(CheckKeys[I],
        LowerCase(BoolToStr(CheckDefaults[I], True))) = 'true';
    end;
    LabelAt('Repeat limits (0 uses Default)', 16, 307);
    for I := Low(Limits) to High(Limits) do
    begin
      LabelAt(LimitLabels[I], 16 + (I div 3) * 312, 329 + (I mod 3) * 34);
      Limits[I] := TSpinEdit.Create(Dialog);
      Limits[I].Parent := Dialog;
      Limits[I].SetBounds(208 + (I div 3) * 312, 325 + (I mod 3) * 34, 80, 26);
      Limits[I].MinValue := Ord(I = 0);
      Limits[I].MaxValue := 255;
      if I = 0 then Limits[I].Value := StrToIntDef(Values.Values[LimitKeys[I]], 3)
      else Limits[I].Value := StrToIntDef(Values.Values[LimitKeys[I]], 0);
    end;
    LabelAt('ANT', 16, 438);
    AntEdit := NoteEdit('ant', 56, 270);
    LabelAt('Rig', 346, 438);
    RigEdit := NoteEdit('rig', 386, 272);
    LabelAt('ANT and Rig go to the log remarks. Other changes restart the server.', 16, 474);
    Button := TButton.Create(Dialog);
    Button.Parent := Dialog;
    Button.SetBounds(388, 496, 168, 36);
    Button.Caption := 'Save';
    Button.ModalResult := mrOk;
    Button.Default := True;
    Button := TButton.Create(Dialog);
    Button.Parent := Dialog;
    Button.SetBounds(566, 496, 92, 36);
    Button.Caption := 'Cancel';
    Button.ModalResult := mrCancel;
    Button.Cancel := True;

    { Compare like with like: settings left at their defaults may be absent. }
    Collect;
    Before.Assign(Values);
    if Dialog.ShowModal <> mrOk then Exit;
    Collect;
    for I := 0 to Values.Count - 1 do
      if Before.Values[Values.Names[I]] <> Values.ValueFromIndex[I] then
        if (Values.Names[I] = 'ant') or (Values.Names[I] = 'rig') then
        begin
          if Result = scNone then Result := scNotes;
        end
        else Result := scServer;
  finally
    Before.Free;
    Dialog.Free;
  end;
end;

end.
