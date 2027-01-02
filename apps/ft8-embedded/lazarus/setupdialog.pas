unit SetupDialog;
{$mode objfpc}{$H+}
interface
uses Classes, Forms, SysUtils;

type
  { Notes apply at once; any other change needs a server restart. }
  TSetupChange = (scNone, scNotes, scServer);

{ Devices holds the rows of the DEVICES command. }
function EditServerSetup(Owner: TComponent; Values, Devices: TStrings): TSetupChange;
function SetupHex(const Bytes: RawByteString): string;
function SetupUnhex(const Hex: string): RawByteString;

implementation
uses Controls, StdCtrls, ExtCtrls, Spin;

const NoRadio = '(none)';

type
  { Lists the models of the chosen maker. Radios holds number, maker and name. }
  TSetupEvents = class
    Radios: TStrings;
    MakerBox, ModelBox: TComboBox;
    procedure MakerChange(Sender: TObject);
  end;

procedure TSetupEvents.MakerChange(Sender: TObject);
var I: Integer; Row: TStringArray;
begin
  ModelBox.Items.Clear;
  for I := 0 to Radios.Count - 1 do
  begin
    Row := Radios[I].Split([#9]);
    if (Length(Row) = 3) and (Row[1] = MakerBox.Text) then
      ModelBox.Items.Add(Row[2] + '  [' + Row[0] + ']');
  end;
  ModelBox.Enabled := ModelBox.Items.Count > 0;
  ModelBox.ItemIndex := -1;
  if ModelBox.Items.Count = 1 then ModelBox.ItemIndex := 0;
end;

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

function EditServerSetup(Owner: TComponent; Values, Devices: TStrings): TSetupChange;
var
  Before, Radios: TStringList;
  Dialog: TForm;
  MakerBox, ModelBox, PortBox, SpeedBox, InputBox, OutputBox: TComboBox;
  Events: TSetupEvents;
  ModeBox, AutoBox, PriorityBox, ScopeBox, SearchBox: TComboBox;
  NameEdit, CallEdit, GridEdit, AntEdit, RigEdit: TEdit;
  Checks: array[0..7] of TCheckBox;
  Limits: array[0..5] of TSpinEdit;
  Button: TButton;
  I: Integer;
  Maker: string;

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
    Result.SetBounds(X, 578, EditWidth, 28);
    Result.MaxLength := 60;
    Result.Text := ConfigValue(Key, '');
  end;

  { A device that is not connected now stays selectable, so that saving another
    setting does not lose it. }
  function DeviceBox(X, Y, BoxWidth: Integer; const Kind, Current: string): TComboBox;
  var Row: string;
  begin
    Result := TComboBox.Create(Dialog);
    Result.Parent := Dialog;
    Result.Style := csDropDownList;
    Result.SetBounds(X, Y, BoxWidth, 28);
    Result.Items.Add('');
    for Row in Devices do
      if Copy(Row, 1, Length(Kind) + 1) = Kind + #9 then
        Result.Items.Add(Copy(Row, Length(Kind) + 2, MaxInt));
    if Result.Items.IndexOf(Current) < 0 then Result.Items.Add(Current);
    Result.ItemIndex := Result.Items.IndexOf(Current);
  end;

  { An input stored in the form of older versions is shown by its name. }
  function InputName: string;
  const Kind = 'AUDIO_IN_NOW'#9;
  var Row: string;
  begin
    Result := ConfigValue('audio_in', '');
    for Row in Devices do
      if Copy(Row, 1, Length(Kind)) = Kind then Exit(Copy(Row, Length(Kind) + 1, MaxInt));
  end;

  procedure ShowRadio(const Model: string);
  var I: Integer; Row: TStringArray;
  begin
    MakerBox.ItemIndex := 0;
    for I := 0 to Radios.Count - 1 do
    begin
      Row := Radios[I].Split([#9]);
      if (Length(Row) <> 3) or (Row[0] <> Model) then Continue;
      MakerBox.ItemIndex := MakerBox.Items.IndexOf(Row[1]);
      Events.MakerChange(nil);
      ModelBox.ItemIndex := ModelBox.Items.IndexOf(Row[2] + '  [' + Model + ']');
      Exit;
    end;
    Events.MakerChange(nil);
  end;

  function ModelNumber: string;
  var Open: Integer;
  begin
    Result := ModelBox.Text;
    Open := LastDelimiter('[', Result);
    if Open = 0 then Exit('');
    Result := Copy(Result, Open + 1, Length(Result) - Open - 1);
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
    if Radios.Count > 0 then Put('rig_model', ModelNumber);
    Put('rig_port', PortBox.Text);
    Put('rig_speed', SpeedBox.Text);
    Put('audio_in', InputBox.Text);
    Put('audio_out', OutputBox.Text);
    Put('tune_audio_out', OutputBox.Text);
  end;

begin
  Result := scNone;
  Before := TStringList.Create;
  Radios := TStringList.Create;
  Events := TSetupEvents.Create;
  Dialog := TForm.CreateNew(Owner, 1);
  try
    Dialog.Caption := 'Setup | Station, CQ and QSO';
    Dialog.BorderStyle := bsDialog;
    Dialog.Position := poMainFormCenter;
    Dialog.ClientWidth := 680;
    Dialog.ClientHeight := 686;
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
    for I := 0 to Devices.Count - 1 do
      if Copy(Devices[I], 1, 4) = 'RIG'#9 then Radios.Add(Copy(Devices[I], 5, MaxInt));
    { The server of a radio missing from the list must not lose it. }
    Maker := ConfigValue('rig_model', '');
    if (Maker <> '') and (Radios.Count > 0) then
    begin
      I := Radios.Count - 1;
      while (I >= 0) and (Copy(Radios[I], 1, Length(Maker) + 1) <> Maker + #9) do Dec(I);
      if I < 0 then Radios.Add(Maker + #9'(other)'#9'Model ' + Maker);
    end;
    LabelAt('Radio', 16, 438);
    MakerBox := TComboBox.Create(Dialog);
    MakerBox.Parent := Dialog;
    MakerBox.Style := csDropDownList;
    MakerBox.SetBounds(148, 434, 162, 28);
    MakerBox.Items.Add(NoRadio);
    for I := 0 to Radios.Count - 1 do
    begin
      Maker := Radios[I].Split([#9])[1];
      if MakerBox.Items.IndexOf(Maker) < 0 then MakerBox.Items.Add(Maker);
    end;
    ModelBox := TComboBox.Create(Dialog);
    ModelBox.Parent := Dialog;
    ModelBox.Style := csDropDownList;
    ModelBox.SetBounds(328, 434, 330, 28);
    Events.Radios := Radios;
    Events.MakerBox := MakerBox;
    Events.ModelBox := ModelBox;
    MakerBox.OnChange := @Events.MakerChange;
    ShowRadio(ConfigValue('rig_model', ''));
    MakerBox.Enabled := Radios.Count > 0;
    LabelAt('Radio port', 16, 473);
    PortBox := DeviceBox(148, 469, 162, 'SERIAL', ConfigValue('rig_port', ''));
    LabelAt('Speed (baud)', 328, 473);
    SpeedBox := DeviceBox(478, 469, 110, 'SPEED', '');
    SpeedBox.Items.CommaText := '"",4800,9600,19200,38400,57600,115200';
    Maker := ConfigValue('rig_speed', '');
    if SpeedBox.Items.IndexOf(Maker) < 0 then SpeedBox.Items.Add(Maker);
    SpeedBox.ItemIndex := SpeedBox.Items.IndexOf(Maker);
    LabelAt('Audio input (RX)', 16, 508);
    InputBox := DeviceBox(148, 504, 510, 'AUDIO_IN', InputName);
    LabelAt('Audio output (TX)', 16, 543);
    OutputBox := DeviceBox(148, 539, 510, 'AUDIO_OUT', ConfigValue('audio_out', ''));
    LabelAt('ANT', 16, 582);
    AntEdit := NoteEdit('ant', 56, 270);
    LabelAt('Rig', 346, 582);
    RigEdit := NoteEdit('rig', 386, 272);
    LabelAt('ANT and Rig go to the log remarks. Other changes restart the server.', 16, 618);
    Button := TButton.Create(Dialog);
    Button.Parent := Dialog;
    Button.SetBounds(388, 640, 168, 36);
    Button.Caption := 'Save';
    Button.ModalResult := mrOk;
    Button.Default := True;
    Button := TButton.Create(Dialog);
    Button.Parent := Dialog;
    Button.SetBounds(566, 640, 92, 36);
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
    Events.Free;
    Radios.Free;
  end;
end;

end.
